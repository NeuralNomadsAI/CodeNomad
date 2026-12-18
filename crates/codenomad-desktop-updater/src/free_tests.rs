use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::TcpListener,
};

use super::{UpdateFeed, github};

fn run_async<F: std::future::Future<Output = ()>>(future: F) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("build test runtime")
        .block_on(future);
}

#[derive(Clone)]
struct FreeRoute {
    status: &'static str,
    location: Option<String>,
    body: Vec<u8>,
}

impl FreeRoute {
    fn ok(body: impl Into<Vec<u8>>) -> Self {
        Self {
            status: "200 OK",
            location: None,
            body: body.into(),
        }
    }

    fn redirect(location: impl Into<String>) -> Self {
        Self {
            status: "302 Found",
            location: Some(location.into()),
            body: Vec::new(),
        }
    }

    fn not_found() -> Self {
        Self {
            status: "404 Not Found",
            location: None,
            body: Vec::new(),
        }
    }
}

/// Serves exact-path routes (optional Location header) and counts api-shaped
/// requests (paths starting with "/repos/").
async fn start_free_server(routes: BTreeMap<String, FreeRoute>) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind free-path test server");
    let addr = listener.local_addr().expect("local addr");
    let routes = Arc::new(routes);
    let hits = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&hits);
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let routes = Arc::clone(&routes);
            let hits = Arc::clone(&counted);
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]);
                let target = head
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/");
                if target.starts_with("/repos/") {
                    hits.fetch_add(1, Ordering::SeqCst);
                }
                let route = routes.get(target).cloned().unwrap_or(FreeRoute {
                    status: "404 Not Found",
                    location: None,
                    body: b"{}".to_vec(),
                });
                let mut head = format!(
                    "HTTP/1.1 {}\r\nContent-Length: {}\r\nConnection: close\r\n",
                    route.status,
                    route.body.len()
                );
                if let Some(location) = &route.location {
                    head.push_str(&format!("Location: {location}\r\n"));
                }
                head.push_str("\r\n");
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(&route.body).await;
            });
        }
    });
    (format!("http://{addr}"), hits)
}

fn stable_release_list(tag: &str) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!([
        {
            "tag_name": tag,
            "draft": false,
            "prerelease": false,
            "published_at": "2026-12-03T11:00:00Z",
            "assets": [{"name": "latest-rune.json"}]
        }
    ]))
    .expect("serialize releases fixture")
}

#[test]
fn stable_free_redirect_path_discovers_candidate_with_zero_api_requests() {
    run_async(async {
        let routes = BTreeMap::from([
            (
                "/NeuralNomadsAI/CodeNomad/releases/latest".to_string(),
                FreeRoute::redirect("/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0"),
            ),
            (
                "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0/latest-rune.json".to_string(),
                FreeRoute::ok(b"{}"),
            ),
        ]);
        let (base, hits) = start_free_server(routes).await;
        let found = github::fetch_release_candidate_with_policy(
            &base,
            "NeuralNomadsAI/CodeNomad",
            "1.2.1",
            UpdateFeed::Stable,
            true,
            false,
        )
        .await
        .expect("free-path discovery succeeds")
        .expect("free-path candidate discovered");
        assert_eq!(found.candidate.tag, "v1.3.0");
        assert_eq!(found.candidate.version, "1.3.0");
        assert!(found.candidate.preview_ordering.is_none());
        // The shared loopback tail keeps producing the API-base-shaped manifest URL.
        assert_eq!(
            found.manifest_url,
            format!("{base}/repos/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0/latest-rune.json")
        );
        assert_eq!(found.release_url, "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0");
        assert_eq!(
            hits.load(Ordering::SeqCst),
            0,
            "stable free path must not touch the API"
        );
    });
}

#[test]
fn stable_free_redirect_to_unexpected_host_falls_back_to_api() {
    run_async(async {
        let routes = BTreeMap::from([
            (
                "/NeuralNomadsAI/CodeNomad/releases/latest".to_string(),
                FreeRoute::redirect("https://evil.example/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0"),
            ),
            (
                "/repos/NeuralNomadsAI/CodeNomad/releases?per_page=100&page=1".to_string(),
                FreeRoute::ok(stable_release_list("v1.3.0")),
            ),
        ]);
        let (base, hits) = start_free_server(routes).await;
        let found = github::fetch_release_candidate_with_policy(
            &base,
            "NeuralNomadsAI/CodeNomad",
            "1.2.1",
            UpdateFeed::Stable,
            true,
            false,
        )
        .await
        .expect("api fallback succeeds")
        .expect("api fallback candidate");
        assert_eq!(found.candidate.tag, "v1.3.0");
        assert!(
            hits.load(Ordering::SeqCst) >= 1,
            "unexpected redirect target must fall back to the API"
        );
    });
}

#[test]
fn stable_free_manifest_probe_404_falls_back_to_api() {
    run_async(async {
        let routes = BTreeMap::from([
            (
                "/NeuralNomadsAI/CodeNomad/releases/latest".to_string(),
                FreeRoute::redirect("/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0"),
            ),
            (
                "/repos/NeuralNomadsAI/CodeNomad/releases?per_page=100&page=1".to_string(),
                FreeRoute::ok(stable_release_list("v1.3.0")),
            ),
        ]);
        let (base, hits) = start_free_server(routes).await;
        let found = github::fetch_release_candidate_with_policy(
            &base,
            "NeuralNomadsAI/CodeNomad",
            "1.2.1",
            UpdateFeed::Stable,
            true,
            false,
        )
        .await
        .expect("api fallback succeeds")
        .expect("api fallback candidate");
        assert_eq!(found.candidate.tag, "v1.3.0");
        assert!(
            hits.load(Ordering::SeqCst) >= 1,
            "missing manifest probe must fall back to the API"
        );
    });
}

#[test]
fn android_newest_release_missing_sig_falls_back_to_older_complete_release() {
    run_async(async {
        let release = |tag: &str, published: &str, assets: &[&str]| {
            serde_json::json!({
                "tag_name": tag,
                "draft": false,
                "prerelease": false,
                "published_at": published,
                "assets": assets
                    .iter()
                    .map(|name| serde_json::json!({"name": name}))
                    .collect::<Vec<_>>(),
            })
        };
        let releases = serde_json::json!([
            release(
                "v1.3.0",
                "2026-12-03T11:00:00Z",
                &["latest-rune.json", "CodeNomad-android-arm64-1.3.0.apk"],
            ),
            release(
                "v1.2.0",
                "2026-12-01T09:00:00Z",
                &[
                    "latest-rune.json",
                    "CodeNomad-android-arm64-1.2.0.apk",
                    "latest-rune.json.sig",
                ],
            ),
        ]);
        let routes = BTreeMap::from([
            (
                "/NeuralNomadsAI/CodeNomad/releases/latest".to_string(),
                FreeRoute::redirect("/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0"),
            ),
            (
                "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0/latest-rune.json".to_string(),
                FreeRoute::ok(b"{}"),
            ),
            (
                "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0/CodeNomad-android-arm64-1.3.0.apk"
                    .to_string(),
                FreeRoute::ok(b"apk"),
            ),
            (
                "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0/latest-rune.json.sig".to_string(),
                FreeRoute::not_found(),
            ),
            (
                "/repos/NeuralNomadsAI/CodeNomad/releases?per_page=100&page=1".to_string(),
                FreeRoute::ok(serde_json::to_vec(&releases).expect("serialize releases fixture")),
            ),
        ]);
        let (base, hits) = start_free_server(routes).await;
        let found = github::fetch_release_candidate_with_policy(
            &base,
            "NeuralNomadsAI/CodeNomad",
            "1.1.0",
            UpdateFeed::Stable,
            true,
            true,
        )
        .await
        .expect("api fallback succeeds")
        .expect("older complete release discovered");
        // Skip-to-older-complete: the sig-less newest release is never offered.
        assert_eq!(found.candidate.tag, "v1.2.0");
        assert!(
            hits.load(Ordering::SeqCst) >= 1,
            "incomplete free candidate must fall back to the API"
        );
    });
}

#[test]
fn android_free_path_probes_exact_expected_apk_names() {
    run_async(async {
        let routes = BTreeMap::from([
            (
                "/NeuralNomadsAI/CodeNomad/releases/latest".to_string(),
                FreeRoute::redirect("/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0"),
            ),
            (
                "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0/latest-rune.json".to_string(),
                FreeRoute::ok(b"{}"),
            ),
            (
                "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0/latest-rune.json.sig".to_string(),
                FreeRoute::ok(b"sig"),
            ),
            (
                // Legacy exact name present...
                "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0/CodeNomad-Rune-android-arm64-1.3.0.apk"
                    .to_string(),
                FreeRoute::ok(b"apk"),
            ),
            (
                // ...while the primary exact name is missing.
                "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0/CodeNomad-android-arm64-1.3.0.apk"
                    .to_string(),
                FreeRoute::not_found(),
            ),
        ]);
        let (base, hits) = start_free_server(routes).await;
        let found = github::fetch_release_candidate_with_policy(
            &base,
            "NeuralNomadsAI/CodeNomad",
            "1.2.1",
            UpdateFeed::Stable,
            true,
            true,
        )
        .await
        .expect("free-path discovery succeeds")
        .expect("free-path candidate discovered");
        assert_eq!(found.candidate.tag, "v1.3.0");
        assert_eq!(found.candidate.version, "1.3.0");
        assert_eq!(
            hits.load(Ordering::SeqCst),
            0,
            "either exact expected APK name suffices without the API"
        );
    });
}

#[test]
fn stable_free_redirect_tag_not_newer_is_up_to_date_without_api() {
    run_async(async {
        let routes = BTreeMap::from([
            (
                "/NeuralNomadsAI/CodeNomad/releases/latest".to_string(),
                FreeRoute::redirect("/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.1"),
            ),
            (
                "/NeuralNomadsAI/CodeNomad/releases/download/v1.2.1/latest-rune.json".to_string(),
                FreeRoute::ok(b"{}"),
            ),
        ]);
        let (base, hits) = start_free_server(routes).await;
        let found = github::fetch_release_candidate_with_policy(
            &base,
            "NeuralNomadsAI/CodeNomad",
            "1.2.1",
            UpdateFeed::Stable,
            true,
            false,
        )
        .await
        .expect("up-to-date check succeeds");
        assert!(found.is_none(), "v1.2.1 == installed must be up-to-date");
        assert_eq!(
            hits.load(Ordering::SeqCst),
            0,
            "up-to-date gate must not touch the API"
        );
    });
}
