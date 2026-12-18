//! Tests for the free-source stable fast path in `latest_stable_only` (github.com non-API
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
use serde_json::json;

use super::fetch::latest_stable_only;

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
    let routes = Router::new().route(
        "/NeuralNomadsAI/CodeNomad/releases/latest",
        get(|| async { redirect("/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0") }),
    );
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
