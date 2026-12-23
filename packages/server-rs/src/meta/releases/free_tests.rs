//! Tests for the free-source paths in `latest_stable_only` and `latest()` (github.com non-API
//! endpoints: zero api.github.com requests on the happy path, silent API fallback on misses).

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    http::StatusCode,
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use reqwest::{Client, Url};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::{
    INTERVAL, backoff_sleep,
    fetch::{latest, latest_stable_only, walk_atom_entries},
    run_with_base,
};
use crate::release_sources::{self as free, parse_atom};
use crate::settings::Settings;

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

#[test]
fn parse_atom_tolerates_attributes_and_whitespace_in_entry_openings() {
    const ATTR_FEED: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
 <entry xml:base="https://github.com/NeuralNomadsAI/CodeNomad/">
  <id>tag:github.com,2008:Repository/1/v1.3.0-dev-20261217-aaaaaaaa</id>
  <updated>2026-12-17T09:00:00Z</updated>
  <link rel="alternate" type="text/html" href="https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0-dev-20261217-aaaaaaaa"/>
  <content type="html">&lt;p&gt;Fixes&lt;/p&gt;</content>
 </entry>
 <entry >
  <id>tag:github.com,2008:Repository/1/v1.2.9</id>
  <updated>2026-12-10T09:00:00Z</updated>
  <link rel="alternate" type="text/html" href="https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.9"/>
  <content type="html">&lt;p&gt;Older&lt;/p&gt;</content>
 </entry>
 <entryignored>decoy</entryignored>
</feed>"#;
    // `<entry …>` with attributes and `<entry >` with whitespace both open real entries
    // (GitHub's own feed emits plain `<entry>`, but atom permits attributes); an element
    // whose name merely starts with "entry" is not one.
    let entries = parse_atom(ATTR_FEED.as_bytes()).expect("attribute-carrying entries parse");
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].tag, "v1.3.0-dev-20261217-aaaaaaaa");
    assert_eq!(entries[0].updated.as_deref(), Some("2026-12-17T09:00:00Z"));
    assert_eq!(entries[0].content.as_deref(), Some("<p>Fixes</p>"));
    assert_eq!(entries[1].tag, "v1.2.9");
    assert_eq!(entries[1].updated.as_deref(), Some("2026-12-10T09:00:00Z"));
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
async fn withdrawn_preview_is_offered_only_a_later_stable() {
    let client = Client::builder().no_proxy().build().unwrap();
    for (published, offered) in [("2026-12-22T23:11:03Z", false), ("2026-12-24T10:00:00Z", true)] {
        let page = json!([{
            "tag_name": "v2.0.7",
            "draft": false,
            "prerelease": false,
            "published_at": published,
            "assets": [{"name": "latest-rune.json"}]
        }]);
        let routes =
            Router::new().route("/repos/NeuralNomadsAI/CodeNomad/releases", get(async move || Json(page.clone())));
        let (base, server) = serve(routes).await;
        let offers = latest(&client, base, "NeuralNomadsAI/CodeNomad", "2.0.7-dev-20261223-074216-4ef7e132", "preview")
            .await
            .unwrap();
        server.abort();
        assert_eq!(offers.update.unwrap().is_some(), offered, "stable published {published}");
    }
}

#[tokio::test]
async fn api_page_installed_entry_with_lost_timestamp_falls_back_to_by_tag_probes() {
    let client = Client::builder().no_proxy().build().unwrap();
    // No releases.atom route: the free branch misses and the API page loop decides. The
    // installed release rides the page with a garbage published_at — that is no baseline (a
    // Some(0) would skip the by-tag probes and offer any candidate, as `ts > 0` always
    // holds), so the by-tag route runs and its NEWER verdict leaves the build up to date.
    let page = json!([
        {
            "tag_name": "v1.3.0-dev-20261217-aaaaaaaa",
            "draft": false,
            "prerelease": true,
            "published_at": "2026-12-17T00:00:00Z",
            "assets": [{"name": "latest-rune.json"}]
        },
        {
            "tag_name": "v1.2.9-dev-20261201-aaaa1111",
            "draft": false,
            "prerelease": true,
            "published_at": "not-a-timestamp",
            "assets": [{"name": "latest-rune.json"}]
        }
    ]);
    let by_tag = json!({
        "tag_name": "v1.2.9-dev-20261201-aaaa1111",
        "draft": false,
        "prerelease": true,
        "published_at": "2026-12-18T00:00:00Z",
        "assets": [{"name": "latest-rune.json"}]
    });
    let by_tag_hits = Arc::new(AtomicUsize::new(0));
    let by_tag_hits_route = by_tag_hits.clone();
    let routes =
        Router::new().route("/repos/NeuralNomadsAI/CodeNomad/releases", get(async move || Json(page.clone()))).route(
            "/repos/NeuralNomadsAI/CodeNomad/releases/tags/v1.2.9-dev-20261201-aaaa1111",
            get(move || {
                let by_tag_hits_route = by_tag_hits_route.clone();
                async move {
                    by_tag_hits_route.fetch_add(1, Ordering::Relaxed);
                    Json(by_tag.clone())
                }
            }),
        );
    let (routes, hits) = counting(routes);
    let (base, server) = serve(routes).await;
    let offers =
        latest(&client, base, "NeuralNomadsAI/CodeNomad", "1.2.9-dev-20261201-aaaa1111", "preview").await.unwrap();
    server.abort();
    assert_eq!(offers.update, Ok(None), "the by-tag probe's NEWER timestamp must decide: no offer");
    assert_eq!(by_tag_hits.load(Ordering::Relaxed), 1, "the by-tag route must run");
    assert!(hits.load(Ordering::Relaxed) >= 1);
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
        // The candidate is a rune-manifest match: a preview legacy-only match with no rune
        // candidate is a whole-branch miss (the API loop takes over), so the lost-timestamp
        // baseline semantics ride the rune candidate here.
        .route(
            "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0-dev-20261217-aaaaaaaa/latest-rune.json",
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

#[tokio::test]
async fn atom_preview_legacy_only_match_without_rune_candidate_falls_back_to_api() {
    // A preview legacy-only (latest.json) match with no rune `compatible` candidate must
    // count as a miss: the API page loop keeps paging for the rune offer the free walk
    // would strand, and the API list decides the offers.
    const ATOM_LEGACY_ONLY: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
 <entry>
  <id>tag:github.com,2008:Repository/1/v1.3.0-dev-20261217-aaaaaaaa</id>
  <updated>2026-12-17T09:00:00Z</updated>
  <link rel="alternate" type="text/html" href="https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0-dev-20261217-aaaaaaaa"/>
  <content type="html">&lt;p&gt;Legacy&lt;/p&gt;</content>
 </entry>
 <entry>
  <id>tag:github.com,2008:Repository/1/v1.2.9</id>
  <updated>2026-12-10T09:00:00Z</updated>
  <link rel="alternate" type="text/html" href="https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.9"/>
  <content type="html">&lt;p&gt;Older&lt;/p&gt;</content>
 </entry>
</feed>"#;
    let page = json!([
        {
            "tag_name": "v1.4.0-dev-20261218-bbbb1111",
            "draft": false,
            "prerelease": true,
            "published_at": "2026-12-18T00:00:00Z",
            "assets": [{"name": "latest-rune.json"}]
        },
        {
            "tag_name": "v1.3.0-dev-20261217-aaaaaaaa",
            "draft": false,
            "prerelease": true,
            "published_at": "2026-12-17T00:00:00Z",
            "assets": [{"name": "latest.json"}]
        }
    ]);
    let routes = Router::new()
        .route("/NeuralNomadsAI/CodeNomad/releases.atom", get(|| async { ATOM_LEGACY_ONLY }))
        // The walk's only asset hit is the legacy latest.json (its rune manifest misses).
        .route(
            "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0-dev-20261217-aaaaaaaa/latest.json",
            get(|| async { Json(json!({})) }),
        )
        .route("/repos/NeuralNomadsAI/CodeNomad/releases", get(async move || Json(page.clone())));
    let (routes, hits) = counting(routes);
    let (base, server) = serve(routes).await;
    let client = Client::builder().no_proxy().build().unwrap();
    let offers = latest(&client, base, "NeuralNomadsAI/CodeNomad", "1.2.8", "preview").await.unwrap();
    server.abort();
    let offer = offers.update.expect("API fallback offer").expect("offer expected");
    assert_eq!(offer["version"], "1.4.0-dev-20261218-bbbb1111");
    assert!(hits.load(Ordering::Relaxed) >= 1, "the legacy-only match must not decide; the API loop runs");
}

#[tokio::test]
async fn atom_channel_match_requires_a_parseable_stamp() {
    // A channel match must be listed with a valid publication timestamp: an alpha entry
    // whose manifest probe hits but whose <updated> is unparseable is no match, and the
    // API page loop decides instead of offering the untimestamped entry.
    const ATOM_BAD_STAMP: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
 <entry>
  <id>tag:github.com,2008:Repository/1/v1.2.9-alpha-20261210-bbbb</id>
  <updated>not-a-timestamp</updated>
  <link rel="alternate" type="text/html" href="https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.9-alpha-20261210-bbbb"/>
  <content type="html">&lt;p&gt;Bad stamp&lt;/p&gt;</content>
 </entry>
 <entry>
  <id>tag:github.com,2008:Repository/1/v1.2.8</id>
  <updated>2026-12-01T09:00:00Z</updated>
  <link rel="alternate" type="text/html" href="https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.8"/>
  <content type="html">&lt;p&gt;Installed&lt;/p&gt;</content>
 </entry>
</feed>"#;
    let page = json!([{
        "tag_name": "v1.3.0-alpha-20261217-cccc3333",
        "draft": false,
        "prerelease": true,
        "published_at": "2026-12-17T00:00:00Z",
        "assets": [{"name": "latest-rune.json"}]
    }]);
    let routes = Router::new()
        .route("/NeuralNomadsAI/CodeNomad/releases.atom", get(|| async { ATOM_BAD_STAMP }))
        .route(
            "/NeuralNomadsAI/CodeNomad/releases/download/v1.2.9-alpha-20261210-bbbb/latest-rune.json",
            get(|| async { Json(json!({})) }),
        )
        .route("/repos/NeuralNomadsAI/CodeNomad/releases", get(async move || Json(page.clone())));
    let (routes, hits) = counting(routes);
    let (base, server) = serve(routes).await;
    let client = Client::builder().no_proxy().build().unwrap();
    let offers = latest(&client, base, "NeuralNomadsAI/CodeNomad", "1.2.8", "alpha").await.unwrap();
    server.abort();
    let offer = offers.update.expect("API fallback offer").expect("offer expected");
    assert_eq!(offer["version"], "1.3.0-alpha-20261217-cccc3333");
    assert!(hits.load(Ordering::Relaxed) >= 1, "the untimestamped match must not decide; the API loop runs");
}

#[tokio::test]
async fn atom_walk_stops_probing_past_the_aggregate_deadline() {
    // Ten alpha entries whose manifest probes each stall 120 ms: with a 250 ms aggregate
    // probe budget the walk gives up after a few probes instead of scanning the whole feed
    // (a full scan would take 1.2 s), and a walk with no complete channel match is a miss
    // the API page loop falls back from.
    const STALL: Duration = Duration::from_millis(120);
    let probes = Arc::new(AtomicUsize::new(0));
    let mut entries = String::new();
    let mut routes = Router::new();
    for n in 0..10 {
        let tag = format!("v1.3.0-alpha-20261218-{n:04}");
        entries.push_str(&format!(
            "<entry><id>tag:github.com,2008:Repository/1/{tag}</id><updated>2026-12-17T09:00:00Z</updated>\
             <link rel=\"alternate\" type=\"text/html\" href=\"https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/{tag}\"/></entry>"
        ));
        let route_probes = probes.clone();
        routes = routes.route(
            &format!("/NeuralNomadsAI/CodeNomad/releases/download/{tag}/latest-rune.json"),
            get(move || async move {
                tokio::time::sleep(STALL).await;
                route_probes.fetch_add(1, Ordering::Relaxed);
                StatusCode::NOT_FOUND
            }),
        );
    }
    let feed = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><feed xmlns=\"http://www.w3.org/2005/Atom\">{entries}</feed>"
    );
    let parsed = parse_atom(feed.as_bytes()).expect("feed parses");
    routes = routes.route("/NeuralNomadsAI/CodeNomad/releases.atom", get(move || async move { feed }));
    let (base, server) = serve(routes).await;
    let client = Client::builder().no_proxy().build().unwrap();
    let free = free::FreeSources::new(base.clone(), "CodeNomad-CLI").unwrap();
    let started = std::time::Instant::now();
    let (list, matched) =
        walk_atom_entries(&free, &parsed, "NeuralNomadsAI/CodeNomad", "alpha", Duration::from_millis(250)).await;
    server.abort();
    assert!(!matched, "the deadline-stranded walk gathers no channel match");
    assert_eq!(list.len(), 10);
    let spent = probes.load(Ordering::Relaxed);
    assert!(spent <= 3, "probe spend is bounded by the aggregate deadline, got {spent} probes");
    assert!(
        started.elapsed() < Duration::from_millis(700),
        "walk must give up well before the 1.2 s full scan, took {:?}",
        started.elapsed()
    );
}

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
