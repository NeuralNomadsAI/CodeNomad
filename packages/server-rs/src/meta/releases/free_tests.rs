//! Tests for the free-source paths in `latest_stable_only` and `latest()` (github.com non-API
//! endpoints: zero api.github.com requests on the happy path, silent API fallback on misses).

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use axum::{
    Json, Router,
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use reqwest::{Client, Url};
use serde_json::{Value, json};

use super::fetch::{latest, latest_stable_only};
use super::free::parse_atom;

async fn serve(routes: Router) -> (Url, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    (base, tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() }))
}

/// Middleware counting api.github.com-shaped requests (path starting with /repos/).
fn counting(routes: Router) -> (Router, Arc<AtomicUsize>) {
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    let routes = routes.layer(middleware::from_fn(move |req: axum::http::Request<axum::body::Body>, next: Next| {
        let counter = counter.clone();
        async move {
            if req.uri().path().starts_with("/repos/") {
                counter.fetch_add(1, Ordering::Relaxed);
            }
            next.run(req).await
        }
    }));
    (routes, hits)
}

fn redirect(to: &str) -> Response {
    (axum::http::StatusCode::FOUND, [("location", to.to_owned())]).into_response()
}

/// The API-shaped fallback routes: `/releases/latest` serving a manifest-less newest stable and
/// the first page carrying the older manifest-bearing `v1.2.0`.
fn api_routes() -> Router {
    let endpoint = json!({
        "tag_name": "v1.3.0",
        "draft": false,
        "prerelease": false,
        "published_at": "2026-12-17T00:00:00Z",
        "assets": [{"name": "latest.json"}]
    });
    let page = json!([
        {
            "tag_name": "v1.3.0",
            "draft": false,
            "prerelease": false,
            "published_at": "2026-12-17T00:00:00Z",
            "assets": [{"name": "latest.json"}]
        },
        {
            "tag_name": "v1.2.0",
            "draft": false,
            "prerelease": false,
            "published_at": "2026-12-10T00:00:00Z",
            "assets": [{"name": "latest-rune.json"}]
        }
    ]);
    Router::new()
        .route("/repos/NeuralNomadsAI/CodeNomad/releases/latest", get(async move || Json(endpoint.clone())))
        .route("/repos/NeuralNomadsAI/CodeNomad/releases", get(async move || Json(page.clone())))
}

#[tokio::test]
async fn stable_free_path_serves_offer_with_zero_api_requests() {
    let routes = Router::new()
        .route(
            "/NeuralNomadsAI/CodeNomad/releases/latest",
            get(|| async { redirect("/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0") }),
        )
        // The redirect landing must succeed: real GitHub returns 200 on a release-tag page, and
        // `stable_redirect_tag` refuses non-2xx landings.
        .route("/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0", get(|| async { "" }))
        .route(
            "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0/latest-rune.json",
            get(|| async { Json(json!({})) }),
        );
    let (routes, hits) = counting(routes);
    let (base, server) = serve(routes).await;
    let client = Client::builder().no_proxy().build().unwrap();
    let (offer, stable) = latest_stable_only(&client, base, "NeuralNomadsAI/CodeNomad", "1.2.1").await.unwrap();
    server.abort();
    let offer = offer.expect("free stable offer");
    assert_eq!(offer["version"], "1.3.0");
    assert_eq!(offer["tag"], "v1.3.0");
    assert_eq!(offer["channel"], "stable");
    assert_eq!(offer["rune"], true);
    assert_eq!(offer["url"], "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0");
    assert!(offer.get("publishedAt").is_none()); // spec: omitted on the stable redirect path
    assert!(offer.get("notes").is_none());
    assert_eq!(stable.as_ref().map(|(v, _)| v.as_str()), Some("1.3.0"));
    assert_eq!(hits.load(Ordering::Relaxed), 0); // zero API requests
}

#[tokio::test]
async fn stable_free_manifest_probe_miss_falls_back_and_ranks_semver_over_the_manifestless_newest() {
    let routes = Router::new()
        .route(
            "/NeuralNomadsAI/CodeNomad/releases/latest",
            get(|| async { redirect("/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0") }),
        )
        .route("/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0", get(|| async { "" }));
    // The manifest probe 404s (route unregistered): the free path misses into the API fallback,
    // whose page ranks the older manifest-bearing release over the manifest-less newest.
    let (routes, hits) = counting(routes.merge(api_routes()));
    let (base, server) = serve(routes).await;
    let client = Client::builder().no_proxy().build().unwrap();
    let (offer, stable) = latest_stable_only(&client, base, "NeuralNomadsAI/CodeNomad", "1.1.0").await.unwrap();
    server.abort();
    let offer = offer.expect("manifest-bearing older stable beats the manifest-less newest");
    assert_eq!(offer["version"], "1.2.0");
    assert_eq!(offer["tag"], "v1.2.0");
    assert_eq!(offer["rune"], true);
    assert_eq!(stable.as_ref().map(|(v, _)| v.as_str()), Some("1.3.0")); // endpoint semantics
    assert!(hits.load(Ordering::Relaxed) >= 1);
}

#[tokio::test]
async fn stable_free_redirect_to_unexpected_host_falls_back_to_api() {
    let client = Client::builder().no_proxy().build().unwrap();

    // Cross-host redirect target: the free path misses and the API path serves the offer.
    let routes = Router::new().route(
        "/NeuralNomadsAI/CodeNomad/releases/latest",
        get(|| async { redirect("https://evil.example/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0") }),
    );
    let (routes, hits) = counting(routes.merge(api_routes()));
    let (base, server) = serve(routes).await;
    let (offer, _) = latest_stable_only(&client, base, "NeuralNomadsAI/CodeNomad", "1.1.0").await.unwrap();
    server.abort();
    assert!(offer.is_some(), "API path must serve the offer after an unexpected redirect host");
    assert!(hits.load(Ordering::Relaxed) >= 1);

    // Same-host wrong-owner redirect path: equally a miss.
    let routes = Router::new().route(
        "/NeuralNomadsAI/CodeNomad/releases/latest",
        get(|| async { redirect("/other/repo/releases/tag/v1.3.0") }),
    );
    let (routes, hits) = counting(routes.merge(api_routes()));
    let (base, server) = serve(routes).await;
    let (offer, _) = latest_stable_only(&client, base, "NeuralNomadsAI/CodeNomad", "1.1.0").await.unwrap();
    server.abort();
    assert!(offer.is_some(), "API path must serve the offer after a wrong-owner redirect path");
    assert!(hits.load(Ordering::Relaxed) >= 1);
}

#[tokio::test]
async fn stable_free_path_blackholed_download_base_falls_back_within_budget() {
    let routes = Router::new()
        .route("/NeuralNomadsAI/CodeNomad/releases/latest", get(|| async { std::future::pending::<Response>().await }));
    let (routes, hits) = counting(routes.merge(api_routes()));
    let (base, server) = serve(routes).await;
    let client = Client::builder().no_proxy().build().unwrap();
    let started = std::time::Instant::now();
    let (offer, _) = latest_stable_only(&client, base, "NeuralNomadsAI/CodeNomad", "1.1.0").await.unwrap();
    assert!(started.elapsed() < std::time::Duration::from_secs(14), "free-path budget must bound the blackhole");
    server.abort();
    assert!(offer.is_some(), "blackholed free path must fall back to the API path");
    assert!(hits.load(Ordering::Relaxed) >= 1);
}

#[tokio::test]
async fn stable_free_redirect_tag_not_newer_returns_no_offer_without_api() {
    let routes = Router::new()
        .route(
            "/NeuralNomadsAI/CodeNomad/releases/latest",
            get(|| async { redirect("/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.1") }),
        )
        .route("/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.1", get(|| async { "" }))
        .route(
            "/NeuralNomadsAI/CodeNomad/releases/download/v1.2.1/latest-rune.json",
            get(|| async { Json(json!({})) }),
        );
    let (routes, hits) = counting(routes);
    let (base, server) = serve(routes).await;
    let client = Client::builder().no_proxy().build().unwrap();
    let (offer, stable) = latest_stable_only(&client, base, "NeuralNomadsAI/CodeNomad", "1.2.1").await.unwrap();
    server.abort();
    assert_eq!(offer, None); // up-to-date costs zero API requests
    assert_eq!(stable.as_ref().map(|(v, _)| v.as_str()), Some("1.2.1"));
    assert_eq!(hits.load(Ordering::Relaxed), 0);
}

// --- Stage 2: the releases.atom walk for preview/alpha offers in `latest()` ---

const ATOM: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
 <entry>
  <id>tag:github.com,2008:Repository/1/v1.3.0-dev-20261217-aaaaaaaa</id>
  <updated>2026-12-17T09:00:00Z</updated>
  <link rel="alternate" type="text/html" href="https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0-dev-20261217-aaaaaaaa"/>
  <content type="html">&lt;p&gt;Fixes&lt;/p&gt;</content>
 </entry>
 <entry>
  <id>tag:github.com,2008:Repository/1/v1.2.9</id>
  <updated>2026-12-10T09:00:00Z</updated>
  <link rel="alternate" type="text/html" href="https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.9"/>
  <content type="html">&lt;p&gt;Older&lt;/p&gt;</content>
 </entry>
</feed>"#;

const ATOM_ALPHA: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
 <entry>
  <id>tag:github.com,2008:Repository/1/v1.3.0-dev-20261217-aaaaaaaa</id>
  <updated>2026-12-17T09:00:00Z</updated>
  <link rel="alternate" type="text/html" href="https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0-dev-20261217-aaaaaaaa"/>
  <content type="html">&lt;p&gt;Fixes&lt;/p&gt;</content>
 </entry>
 <entry>
  <id>tag:github.com,2008:Repository/1/v1.2.9-alpha-20261210-bbbb</id>
  <updated>2026-12-10T09:00:00Z</updated>
  <link rel="alternate" type="text/html" href="https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.9-alpha-20261210-bbbb"/>
  <content type="html">&lt;p&gt;Alpha&lt;/p&gt;</content>
 </entry>
 <entry>
  <id>tag:github.com,2008:Repository/1/v1.2.8</id>
  <updated>2026-12-01T09:00:00Z</updated>
  <link rel="alternate" type="text/html" href="https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.8"/>
  <content type="html">&lt;p&gt;Installed&lt;/p&gt;</content>
 </entry>
</feed>"#;

const ATOM_STABLE_ONLY: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
 <entry>
  <id>tag:github.com,2008:Repository/1/v1.3.0</id>
  <updated>2026-12-17T09:00:00Z</updated>
  <link rel="alternate" type="text/html" href="https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0"/>
  <content type="html">&lt;p&gt;Stable&lt;/p&gt;</content>
 </entry>
 <entry>
  <id>tag:github.com,2008:Repository/1/v1.2.9</id>
  <updated>2026-12-10T09:00:00Z</updated>
  <link rel="alternate" type="text/html" href="https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.9"/>
  <content type="html">&lt;p&gt;Older&lt;/p&gt;</content>
 </entry>
</feed>"#;

const ATOM_CANDIDATE_ONLY: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
 <entry>
  <id>tag:github.com,2008:Repository/1/v1.3.0-dev-20261217-aaaaaaaa</id>
  <updated>2026-12-17T09:00:00Z</updated>
  <link rel="alternate" type="text/html" href="https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0-dev-20261217-aaaaaaaa"/>
  <content type="html">&lt;p&gt;Fixes&lt;/p&gt;</content>
 </entry>
</feed>"#;

const ATOM_LOST_INSTALLED: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
 <entry>
  <id>tag:github.com,2008:Repository/1/v1.3.0-dev-20261217-aaaaaaaa</id>
  <updated>2026-12-17T09:00:00Z</updated>
  <link rel="alternate" type="text/html" href="https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0-dev-20261217-aaaaaaaa"/>
  <content type="html">&lt;p&gt;Fixes&lt;/p&gt;</content>
 </entry>
 <entry>
  <id>tag:github.com,2008:Repository/1/v1.2.9</id>
  <updated>not-a-timestamp</updated>
  <link rel="alternate" type="text/html" href="https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.9"/>
  <content type="html">&lt;p&gt;Installed&lt;/p&gt;</content>
 </entry>
</feed>"#;

#[test]
fn parse_atom_extracts_entries_newest_first_with_unescaped_content() {
    let entries = parse_atom(ATOM.as_bytes()).expect("feed bytes parse");
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].tag, "v1.3.0-dev-20261217-aaaaaaaa");
    assert_eq!(entries[0].updated.as_deref(), Some("2026-12-17T09:00:00Z"));
    assert_eq!(entries[0].content.as_deref(), Some("<p>Fixes</p>"));
    assert_eq!(entries[1].tag, "v1.2.9");
    assert_eq!(parse_atom(b"not-a-feed"), None);
    assert_eq!(parse_atom(br#"<feed xmlns="http://www.w3.org/2005/Atom"></feed>"#), Some(vec![]));
}

#[tokio::test]
async fn atom_free_path_preview_offer_with_notes_and_zero_api_requests() {
    let routes = Router::new()
        .route("/NeuralNomadsAI/CodeNomad/releases.atom", get(|| async { ATOM }))
        .route(
            "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0-dev-20261217-aaaaaaaa/latest-rune.json",
            get(|| async { Json(json!({})) }),
        )
        // Controller ruling (Option A): the installed tag rides the feed window, so both
        // baselines come from the feed (`known` from `<updated>`, `known_rune` from this free
        // probe) and the happy path is genuinely zero-API.
        .route("/NeuralNomadsAI/CodeNomad/releases/download/v1.2.9/latest-rune.json", get(|| async { Json(json!({})) }))
        .route(
            "/NeuralNomadsAI/CodeNomad/releases/latest",
            get(|| async { redirect("/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0") }),
        )
        .route("/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0", get(|| async { "" }))
        .route(
            "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0/latest-rune.json",
            get(|| async { Json(json!({})) }),
        );
    let (routes, hits) = counting(routes);
    let (base, server) = serve(routes).await;
    let client = Client::builder().no_proxy().build().unwrap();
    let offers = latest(&client, base, "NeuralNomadsAI/CodeNomad", "1.2.9", "preview").await.unwrap();
    server.abort();
    let offer = offers.update.expect("free preview offer").expect("offer expected");
    assert_eq!(offer["version"], "1.3.0-dev-20261217-aaaaaaaa");
    assert_eq!(offer["channel"], "preview"); // tag shape: not alpha, prerelease suffix
    assert_eq!(offer["publishedAt"], "2026-12-17T09:00:00Z");
    assert_eq!(offer["notes"], "<p>Fixes</p>");
    assert_eq!(offer["url"], "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0-dev-20261217-aaaaaaaa");
    assert_eq!(offer["rune"], true);
    assert_eq!(offers.stable.as_ref().map(|(v, _)| v.as_str()), Some("1.3.0"));
    assert_eq!(offers.stable_rune.as_ref().map(|offer| &offer["version"]), Some(&json!("1.3.0")));
    assert_eq!(hits.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn atom_alpha_walk_skips_entries_without_rune_manifest() {
    let routes = Router::new()
        .route("/NeuralNomadsAI/CodeNomad/releases.atom", get(|| async { ATOM_ALPHA }))
        // Entry 1's manifest probe misses (route unregistered); the walk continues to entry 2.
        .route(
            "/NeuralNomadsAI/CodeNomad/releases/download/v1.2.9-alpha-20261210-bbbb/latest-rune.json",
            get(|| async { Json(json!({})) }),
        )
        .route(
            "/NeuralNomadsAI/CodeNomad/releases/download/v1.2.8/latest-rune.json",
            get(|| async { Json(json!({})) }),
        );
    let (routes, hits) = counting(routes);
    let (base, server) = serve(routes).await;
    let client = Client::builder().no_proxy().build().unwrap();
    let offers = latest(&client, base, "NeuralNomadsAI/CodeNomad", "1.2.8", "alpha").await.unwrap();
    server.abort();
    let offer = offers.update.expect("alpha offer").expect("offer expected");
    assert_eq!(offer["version"], "1.2.9-alpha-20261210-bbbb");
    assert_eq!(offer["channel"], "alpha");
    assert_eq!(offer["rune"], true);
    assert_eq!(hits.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn atom_candidate_falling_off_the_feed_falls_back_to_api() {
    let client = Client::builder().no_proxy().build().unwrap();
    let api = || {
        Router::new().route(
            "/repos/NeuralNomadsAI/CodeNomad/releases",
            get(|| async {
                Json(json!([
                    {
                        "tag_name": "v1.4.0-dev-20261218-bbbb1111",
                        "draft": false,
                        "prerelease": true,
                        "published_at": "2026-12-18T00:00:00Z",
                        "html_url": "https://example.invalid/newest",
                        "assets": [{"name": "latest.json"}]
                    },
                    {
                        "tag_name": "v1.3.0-dev-20261217-aaaaaaaa",
                        "draft": false,
                        "prerelease": true,
                        "published_at": "2026-12-17T00:00:00Z",
                        "html_url": "https://example.invalid/compatible",
                        "assets": [{"name": "latest-rune.json"}]
                    }
                ]))
            }),
        )
    };
    // Flavor 1: the atom lists only stable entries — no preview channel match → API fallback.
    let (routes, hits) = counting(
        Router::new().route("/NeuralNomadsAI/CodeNomad/releases.atom", get(|| async { ATOM_STABLE_ONLY })).merge(api()),
    );
    let (base, server) = serve(routes).await;
    let offers = latest(&client, base, "NeuralNomadsAI/CodeNomad", "1.2.0", "preview").await.unwrap();
    server.abort();
    let offer = offers.update.expect("API fallback offer").expect("offer expected");
    assert_eq!(offer["version"], "1.4.0-dev-20261218-bbbb1111"); // the offer rides the API list
    assert_eq!(offer["channel"], "preview");
    assert!(hits.load(Ordering::Relaxed) >= 1);

    // Flavor 2: the atom page 404s entirely — the same API fallback.
    let (routes, hits) = counting(api());
    let (base, server) = serve(routes).await;
    let offers = latest(&client, base, "NeuralNomadsAI/CodeNomad", "1.2.0", "preview").await.unwrap();
    server.abort();
    let offer = offers.update.expect("API fallback offer").expect("offer expected");
    assert_eq!(offer["version"], "1.4.0-dev-20261218-bbbb1111");
    assert!(hits.load(Ordering::Relaxed) >= 1);
}

#[tokio::test]
async fn latest_atom_fallback_finds_the_older_manifested_stable_across_pages() {
    let page1 = json!({
        "tag_name": "v1.3.0",
        "draft": false,
        "prerelease": false,
        "published_at": "2026-12-17T00:00:00Z",
        "html_url": "https://example.invalid/stable",
        "assets": [{"name": "latest.json"}]
    });
    let routes =
        Router::new().route(
            "/repos/NeuralNomadsAI/CodeNomad/releases",
            get(move |uri: axum::http::Uri| {
                let page1 = (0..29)
                    .map(|n| {
                        json!({
                            "tag_name": format!("v9.9.0-alpha-20261101-eeee{n:04}"),
                            "draft": false,
                            "prerelease": true,
                            "published_at": "2026-11-01T00:00:00Z",
                            "assets": [{"name": "latest-rune.json"}]
                        })
                    })
                    .chain(std::iter::once(page1.clone()))
                    .collect::<Vec<_>>();
                let page2 = json!([
                    {
                        "tag_name": "v1.2.0",
                        "draft": false,
                        "prerelease": false,
                        "published_at": "2026-12-10T00:00:00Z",
                        "html_url": "https://example.invalid/rune",
                        "assets": [{"name": "latest-rune.json"}]
                    },
                    {
                        "tag_name": "v1.2.0-dev-20261209-cccc2222",
                        "draft": false,
                        "prerelease": true,
                        "published_at": "2026-12-09T00:00:00Z",
                        "assets": [{"name": "latest-rune.json"}]
                    }
                ]);
                async move {
                    if uri.query() == Some("per_page=30&page=2") { Json(page2) } else { Json(Value::Array(page1)) }
                }
            }),
        );
    let (routes, hits) = counting(routes);
    let (base, server) = serve(routes).await;
    let client = Client::builder().no_proxy().build().unwrap();
    let offers = latest(&client, base, "NeuralNomadsAI/CodeNomad", "1.1.0", "preview").await.unwrap();
    server.abort();
    let stable_rune = offers.stable_rune.expect("page-2 rune stable offer");
    assert_eq!(stable_rune["version"], "1.2.0"); // SemVer-max across pages with the manifest requirement
    assert_eq!(stable_rune["rune"], true);
    assert_eq!(offers.stable.as_ref().map(|(v, _)| v.as_str()), Some("1.3.0"));
    assert!(hits.load(Ordering::Relaxed) >= 2);
}

#[tokio::test]
async fn atom_window_missing_installed_tag_probes_by_tag_then_semver() {
    let client = Client::builder().no_proxy().build().unwrap();
    let installed = json!({
        "tag_name": "v0.9.0-dev-20261101-aaaa1111",
        "draft": false,
        "prerelease": true,
        "published_at": "2026-11-01T00:00:00Z",
        "assets": [{"name": "latest-rune.json"}]
    });

    // Flavor 1: the by-tag API route timestamps the installed release → offer via the baseline.
    let routes = Router::new()
        .route("/NeuralNomadsAI/CodeNomad/releases.atom", get(|| async { ATOM_CANDIDATE_ONLY }))
        .route(
            "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0-dev-20261217-aaaaaaaa/latest-rune.json",
            get(|| async { Json(json!({})) }),
        )
        .route(
            "/repos/NeuralNomadsAI/CodeNomad/releases/tags/v0.9.0-dev-20261101-aaaa1111",
            get(async move || Json(installed.clone())),
        );
    let (routes, hits) = counting(routes);
    let (base, server) = serve(routes).await;
    let offers =
        latest(&client, base, "NeuralNomadsAI/CodeNomad", "v0.9.0-dev-20261101-aaaa1111", "preview").await.unwrap();
    server.abort();
    let offer = offers.update.expect("by-tag baseline offer").expect("offer expected");
    assert_eq!(offer["version"], "1.3.0-dev-20261217-aaaaaaaa");
    assert!(hits.load(Ordering::Relaxed) >= 1, "the by-tag route must be hit");

    // Flavor 2: the by-tag routes 404 for both prefixes → the SemVer fallback decides.
    let routes =
        Router::new().route("/NeuralNomadsAI/CodeNomad/releases.atom", get(|| async { ATOM_CANDIDATE_ONLY })).route(
            "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0-dev-20261217-aaaaaaaa/latest-rune.json",
            get(|| async { Json(json!({})) }),
        );
    let (routes, hits) = counting(routes);
    let (base, server) = serve(routes).await;
    let offers =
        latest(&client, base, "NeuralNomadsAI/CodeNomad", "v0.9.0-dev-20261101-aaaa1111", "preview").await.unwrap();
    server.abort();
    let offer = offers.update.expect("SemVer fallback offer").expect("offer expected");
    assert_eq!(offer["version"], "1.3.0-dev-20261217-aaaaaaaa");
    assert!(hits.load(Ordering::Relaxed) >= 1, "the by-tag probe ran and missed");
}

#[tokio::test]
async fn atom_installed_entry_with_lost_timestamp_falls_back_to_by_tag_probes() {
    let client = Client::builder().no_proxy().build().unwrap();
    let installed = json!({
        "tag_name": "v1.2.9",
        "draft": false,
        "prerelease": false,
        "published_at": "2026-12-18T00:00:00Z",
        "assets": [{"name": "latest.json"}]
    });
    let routes = Router::new()
        .route("/NeuralNomadsAI/CodeNomad/releases.atom", get(|| async { ATOM_LOST_INSTALLED }))
        // The candidate is legacy-only: its rune manifest misses, latest.json hits.
        .route(
            "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0-dev-20261217-aaaaaaaa/latest.json",
            get(|| async { Json(json!({})) }),
        )
        .route("/repos/NeuralNomadsAI/CodeNomad/releases/tags/v1.2.9", get(async move || Json(installed.clone())));
    let (routes, hits) = counting(routes);
    let (base, server) = serve(routes).await;
    let offers = latest(&client, base, "NeuralNomadsAI/CodeNomad", "1.2.9", "preview").await.unwrap();
    server.abort();
    // The installed entry's unparseable <updated> must not become a Some(0) baseline (which
    // would skip the by-tag probes and offer any candidate, as `timestamp > 0` always holds).
    // The probe runs and its verdict decides: the installed release is NEWER than the candidate,
    // so no offer is made.
    assert_eq!(offers.update, Ok(None));
    assert!(hits.load(Ordering::Relaxed) >= 1, "the by-tag probe must run and decide");
}
