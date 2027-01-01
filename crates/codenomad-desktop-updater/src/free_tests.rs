use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::TcpListener,
};

use super::{PreviewOrdering, UpdateFeed, free, github};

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
    last_modified: Option<String>,
    body: Vec<u8>,
    /// Stall before replying, simulating an unresponsive route.
    delay: Option<Duration>,
}

impl FreeRoute {
    fn ok(body: impl Into<Vec<u8>>) -> Self {
        Self {
            status: "200 OK",
            location: None,
            last_modified: None,
            body: body.into(),
            delay: None,
        }
    }

    fn ok_with_last_modified(body: impl Into<Vec<u8>>, last_modified: impl Into<String>) -> Self {
        Self {
            last_modified: Some(last_modified.into()),
            ..Self::ok(body)
        }
    }

    fn redirect(location: impl Into<String>) -> Self {
        Self {
            status: "302 Found",
            location: Some(location.into()),
            ..Self::ok(b"")
        }
    }

    fn not_found() -> Self {
        Self {
            status: "404 Not Found",
            ..Self::ok(b"")
        }
    }

    /// A 404 that stalls `delay` first: an unresponsive probe route.
    fn stalling_not_found(delay: Duration) -> Self {
        Self {
            status: "404 Not Found",
            delay: Some(delay),
            ..Self::ok(b"")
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
                    last_modified: None,
                    body: b"{}".to_vec(),
                    delay: None,
                });
                if let Some(delay) = route.delay {
                    tokio::time::sleep(delay).await;
                }
                let mut head = format!(
                    "HTTP/1.1 {}\r\nContent-Length: {}\r\nConnection: close\r\n",
                    route.status,
                    route.body.len()
                );
                if let Some(location) = &route.location {
                    head.push_str(&format!("Location: {location}\r\n"));
                }
                if let Some(last_modified) = &route.last_modified {
                    head.push_str(&format!("Last-Modified: {last_modified}\r\n"));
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

fn preview_release_list(tag: &str) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!([
        {
            "tag_name": tag,
            "draft": false,
            "prerelease": true,
            "published_at": "2026-12-18T09:00:00Z",
            "assets": [{"name": "latest-rune.json"}]
        }
    ]))
    .expect("serialize releases fixture")
}

/// Minimal GitHub-shaped `releases.atom` feed: newest-first `(tag, updated)` entries.
fn atom_feed(entries: &[(&str, &str)]) -> Vec<u8> {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <feed xmlns=\"http://www.w3.org/2005/Atom\" xml:lang=\"en-US\">\n\
         <id>tag:github.com,2008:https://github.com/NeuralNomadsAI/CodeNomad/releases</id>\n\
         <link type=\"text/html\" rel=\"alternate\" href=\"https://github.com/NeuralNomadsAI/CodeNomad/releases\"/>\n\
         <title>Release Notes</title>\n\
         <updated>2026-12-17T09:00:00Z</updated>\n",
    );
    for (tag, updated) in entries {
        xml.push_str(&format!(
            "<entry>\n\
             <id>tag:github.com,2008:https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/{tag}</id>\n\
             <updated>{updated}</updated>\n\
             <link rel=\"alternate\" type=\"text/html\" href=\"https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/{tag}\"/>\n\
             <title>{tag}</title>\n\
             <content type=\"html\">&lt;p&gt;Notes for {tag}&lt;/p&gt;</content>\n\
             </entry>\n"
        ));
    }
    xml.push_str("</feed>");
    xml.into_bytes()
}

#[test]
fn stable_free_redirect_path_discovers_candidate_with_zero_api_requests() {
    run_async(async {
        let routes = BTreeMap::from([
            (
                "/NeuralNomadsAI/CodeNomad/releases/latest".to_string(),
                FreeRoute::redirect("/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0"),
            ),
            // The redirect landing must answer 2xx for the tag to count at all.
            (
                "/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0".to_string(),
                FreeRoute::ok(b""),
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
            github::ReleaseAssetFilter::Any,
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
            format!(
                "{base}/repos/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0/latest-rune.json"
            )
        );
        assert_eq!(
            found.release_url,
            "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0"
        );
        assert_eq!(
            hits.load(Ordering::SeqCst),
            0,
            "stable free path must not touch the API"
        );
    });
}

#[test]
fn counted_check_gives_the_tag_and_falls_back_to_github() {
    run_async(async {
        let tag_page = |tag: &str| format!("/NeuralNomadsAI/CodeNomad/releases/tag/{tag}");
        let routes = BTreeMap::from([
            (
                "/counted".to_string(),
                FreeRoute::redirect(tag_page("v1.4.0")),
            ),
            (
                "/elsewhere".to_string(),
                FreeRoute::redirect("/other/tag/v9.9.9"),
            ),
            ("/other/tag/v9.9.9".to_string(), FreeRoute::ok(b"")),
            (
                "/NeuralNomadsAI/CodeNomad/releases/latest".to_string(),
                FreeRoute::redirect(tag_page("v1.3.0")),
            ),
            (tag_page("v1.3.0"), FreeRoute::ok(b"")),
            (tag_page("v1.4.0"), FreeRoute::ok(b"")),
        ]);
        let (base, hits) = start_free_server(routes).await;
        let origin = url::Url::parse(&base).unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        for (check, expected) in [
            (Some("/counted"), "v1.4.0"),
            (Some("/unavailable"), "v1.3.0"),
            (Some("/elsewhere"), "v1.3.0"),
            (None, "v1.3.0"),
        ] {
            let check = check.map(|path| origin.join(path).unwrap());
            let tag =
                free::latest_tag(&client, check, &origin, "NeuralNomadsAI", "CodeNomad", true)
                    .await;
            assert_eq!(tag.as_deref(), Some(expected));
        }
        assert_eq!(hits.load(Ordering::SeqCst), 0);
    });
}

#[test]
fn stable_free_redirect_gates_preview_by_last_modified() {
    run_async(async {
        let base_routes = |last_modified: Option<&str>| {
            let manifest = match last_modified {
                Some(lm) => FreeRoute::ok_with_last_modified(b"{}", lm),
                None => FreeRoute::ok(b"{}"),
            };
            BTreeMap::from([
                (
                    "/NeuralNomadsAI/CodeNomad/releases/latest".to_string(),
                    FreeRoute::redirect("/NeuralNomadsAI/CodeNomad/releases/tag/v2.1.2"),
                ),
                (
                    "/NeuralNomadsAI/CodeNomad/releases/tag/v2.1.2".to_string(),
                    FreeRoute::ok(b""),
                ),
                (
                    "/NeuralNomadsAI/CodeNomad/releases/download/v2.1.2/latest-rune.json"
                        .to_string(),
                    manifest,
                ),
            ])
        };

        let (base, hits) =
            start_free_server(base_routes(Some("Sat, 26 Dec 2026 14:00:53 GMT"))).await;
        for (current, expected) in [
            ("2.1.2-dev-20261230-114307-6c49e3dc", None),
            ("2.1.2-dev-20261225-000000-6c49e3dc", Some("2.1.2")),
        ] {
            let found = github::fetch_release_candidate_with_policy(
                &base,
                "NeuralNomadsAI/CodeNomad",
                current,
                UpdateFeed::Stable,
                true,
                github::ReleaseAssetFilter::Any,
            )
            .await
            .expect("free stable check succeeds");
            assert_eq!(found.map(|r| r.candidate.version).as_deref(), expected);
        }
        assert_eq!(hits.load(Ordering::SeqCst), 0);

        let mut fallback_routes = base_routes(None);
        fallback_routes.insert(
            "/repos/NeuralNomadsAI/CodeNomad/releases?per_page=100&page=1".to_string(),
            FreeRoute::ok(
                br#"[{"tag_name":"v2.1.2","draft":false,"prerelease":false,"published_at":"2026-12-26T14:01:25Z","assets":[{"name":"latest-rune.json"}]}]"#,
            ),
        );
        for (current, expected) in [
            ("2.1.2-dev-20261225-000000-6c49e3dc", Some("2.1.2")),
            ("2.1.2-dev-20261230-114307-6c49e3dc", None),
        ] {
            let (base, hits) = start_free_server(fallback_routes.clone()).await;
            let found = github::fetch_release_candidate_with_policy(
                &base,
                "NeuralNomadsAI/CodeNomad",
                current,
                UpdateFeed::Stable,
                true,
                github::ReleaseAssetFilter::Any,
            )
            .await
            .expect("api fallback check succeeds");
            assert_eq!(found.map(|r| r.candidate.version).as_deref(), expected);
            assert!(hits.load(Ordering::SeqCst) >= 1);
        }
    });
}

#[test]
fn stable_free_redirect_to_unexpected_host_falls_back_to_api() {
    run_async(async {
        let routes = BTreeMap::from([
            (
                "/NeuralNomadsAI/CodeNomad/releases/latest".to_string(),
                FreeRoute::redirect(
                    "https://evil.example/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0",
                ),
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
            github::ReleaseAssetFilter::Any,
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
            github::ReleaseAssetFilter::Any,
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
fn stable_free_redirect_landing_non_2xx_falls_back_to_api() {
    run_async(async {
        let routes = BTreeMap::from([
            (
                "/NeuralNomadsAI/CodeNomad/releases/latest".to_string(),
                FreeRoute::redirect("/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0"),
            ),
            // The tag-page landing answers 404: an error-page landing is no tag, so the
            // manifest route below must never be probed and the API walk must decide.
            (
                "/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0".to_string(),
                FreeRoute::not_found(),
            ),
            (
                "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0/latest-rune.json".to_string(),
                FreeRoute::ok(b"{}"),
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
            github::ReleaseAssetFilter::Any,
        )
        .await
        .expect("api fallback succeeds")
        .expect("api fallback candidate");
        assert_eq!(found.candidate.tag, "v1.3.0");
        assert!(
            hits.load(Ordering::SeqCst) >= 1,
            "a non-2xx redirect landing must fall back to the API"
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
            github::ReleaseAssetFilter::AndroidApk,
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
            // The redirect landing must answer 2xx for the tag to count at all.
            (
                "/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0".to_string(),
                FreeRoute::ok(b""),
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
            github::ReleaseAssetFilter::AndroidApk,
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
            // The redirect landing must answer 2xx for the tag to count at all.
            (
                "/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.1".to_string(),
                FreeRoute::ok(b""),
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
            github::ReleaseAssetFilter::Any,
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

#[test]
fn preview_atom_walk_discovers_candidate_with_zero_api_requests() {
    run_async(async {
        let routes = BTreeMap::from([
            (
                "/NeuralNomadsAI/CodeNomad/releases.atom".to_string(),
                FreeRoute::ok(atom_feed(&[
                    ("v1.3.0-dev-20261217-aaaaaaaa", "2026-12-17T09:00:00Z"),
                    ("v1.2.0-dev-20261101-aaaa1111", "2026-12-01T09:00:00Z"),
                ])),
            ),
            (
                "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0-dev-20261217-aaaaaaaa/latest-rune.json"
                    .to_string(),
                FreeRoute::ok(b"{}"),
            ),
            (
                "/NeuralNomadsAI/CodeNomad/releases/download/v1.2.0-dev-20261101-aaaa1111/latest-rune.json"
                    .to_string(),
                FreeRoute::ok(b"{}"),
            ),
        ]);
        let (base, hits) = start_free_server(routes).await;
        let found = github::fetch_release_candidate_with_policy(
            &base,
            "NeuralNomadsAI/CodeNomad",
            "1.2.0-dev-20261101-aaaa1111",
            UpdateFeed::Preview,
            true,
            github::ReleaseAssetFilter::Any,
        )
        .await
        .expect("atom walk discovery succeeds")
        .expect("atom walk candidate discovered");
        assert_eq!(found.candidate.tag, "v1.3.0-dev-20261217-aaaaaaaa");
        assert_eq!(found.candidate.version, "1.3.0-dev-20261217-aaaaaaaa");
        assert_eq!(
            found.candidate.preview_ordering,
            Some(PreviewOrdering {
                installed_published_at: "2026-12-01T09:00:00Z".into(),
                candidate_published_at: "2026-12-17T09:00:00Z".into(),
            })
        );
        assert_eq!(
            hits.load(Ordering::SeqCst),
            0,
            "preview atom walk must not touch the API"
        );
    });
}

#[test]
fn android_atom_walk_requires_apk_and_sig_probes() {
    run_async(async {
        let download = |tag: &str, name: &str| {
            format!("/NeuralNomadsAI/CodeNomad/releases/download/{tag}/{name}")
        };
        let newest = "v1.3.0-dev-20261217-aaaaaaaa";
        let complete = "v1.2.5-dev-20261210-bbbb2222";
        let installed = "v1.2.0-dev-20261101-aaaa1111";
        let routes = BTreeMap::from([
            (
                "/NeuralNomadsAI/CodeNomad/releases.atom".to_string(),
                FreeRoute::ok(atom_feed(&[
                    (newest, "2026-12-17T09:00:00Z"),
                    (complete, "2026-12-10T09:00:00Z"),
                    (installed, "2026-12-01T09:00:00Z"),
                ])),
            ),
            // Newest dev release: manifest + APK present, signature missing → skipped.
            (download(newest, "latest-rune.json"), FreeRoute::ok(b"{}")),
            (
                download(
                    newest,
                    "CodeNomad-android-arm64-1.3.0-dev-20261217-aaaaaaaa.apk",
                ),
                FreeRoute::ok(b"apk"),
            ),
            (
                download(newest, "latest-rune.json.sig"),
                FreeRoute::not_found(),
            ),
            // Older dev release: every completeness probe answers 200 → the candidate.
            (download(complete, "latest-rune.json"), FreeRoute::ok(b"{}")),
            (
                download(
                    complete,
                    "CodeNomad-android-arm64-1.2.5-dev-20261210-bbbb2222.apk",
                ),
                FreeRoute::ok(b"apk"),
            ),
            (
                download(complete, "latest-rune.json.sig"),
                FreeRoute::ok(b"sig"),
            ),
            // Installed entry: manifest probe backs the feed-derived baseline.
            (
                download(installed, "latest-rune.json"),
                FreeRoute::ok(b"{}"),
            ),
        ]);
        let (base, hits) = start_free_server(routes).await;
        let found = github::fetch_release_candidate_with_policy(
            &base,
            "NeuralNomadsAI/CodeNomad",
            "1.2.0-dev-20261101-aaaa1111",
            UpdateFeed::Preview,
            true,
            github::ReleaseAssetFilter::AndroidApk,
        )
        .await
        .expect("android atom walk succeeds")
        .expect("older complete release discovered");
        assert_eq!(found.candidate.tag, "v1.2.5-dev-20261210-bbbb2222");
        assert_eq!(
            found.candidate.preview_ordering,
            Some(PreviewOrdering {
                installed_published_at: "2026-12-01T09:00:00Z".into(),
                candidate_published_at: "2026-12-10T09:00:00Z".into(),
            })
        );
        assert_eq!(
            hits.load(Ordering::SeqCst),
            0,
            "android atom walk must not touch the API"
        );
    });
}

#[test]
fn atom_missing_installed_tag_uses_by_tag_api_probe_then_semver() {
    run_async(async {
        let candidate = "v1.3.0-dev-20261217-aaaaaaaa";
        let installed = "v1.2.0-dev-20261101-aaaa1111";
        let atom_route = (
            "/NeuralNomadsAI/CodeNomad/releases.atom".to_string(),
            FreeRoute::ok(atom_feed(&[(candidate, "2026-12-17T09:00:00Z")])),
        );
        let manifest_route = (
            format!("/NeuralNomadsAI/CodeNomad/releases/download/{candidate}/latest-rune.json"),
            FreeRoute::ok(b"{}"),
        );
        let by_tag_route = (
            format!("/repos/NeuralNomadsAI/CodeNomad/releases/tags/{installed}"),
            FreeRoute::ok(
                serde_json::to_vec(&serde_json::json!({
                    "tag_name": installed,
                    "draft": false,
                    "prerelease": true,
                    "published_at": "2026-12-01T09:00:00Z",
                    "assets": [{"name": "latest-rune.json"}]
                }))
                .expect("serialize by-tag fixture"),
            ),
        );

        // The by-tag probe supplies the installed baseline → publication ordering decides.
        let (base, hits) = start_free_server(BTreeMap::from([
            atom_route.clone(),
            manifest_route.clone(),
            by_tag_route,
        ]))
        .await;
        let found = github::fetch_release_candidate_with_policy(
            &base,
            "NeuralNomadsAI/CodeNomad",
            "1.2.0-dev-20261101-aaaa1111",
            UpdateFeed::Preview,
            true,
            github::ReleaseAssetFilter::Any,
        )
        .await
        .expect("by-tag baseline discovery succeeds")
        .expect("ordered candidate discovered");
        assert_eq!(found.candidate.tag, candidate);
        assert_eq!(
            found.candidate.preview_ordering,
            Some(PreviewOrdering {
                installed_published_at: "2026-12-01T09:00:00Z".into(),
                candidate_published_at: "2026-12-17T09:00:00Z".into(),
            })
        );
        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "only the by-tag probe may touch the API"
        );

        // The by-tag route 404s → no baseline at all → preview_ordering is None and the
        // strictly-newer SemVer gate admits the candidate.
        let (base, hits) = start_free_server(BTreeMap::from([atom_route, manifest_route])).await;
        let found = github::fetch_release_candidate_with_policy(
            &base,
            "NeuralNomadsAI/CodeNomad",
            "1.2.0-dev-20261101-aaaa1111",
            UpdateFeed::Preview,
            true,
            github::ReleaseAssetFilter::Any,
        )
        .await
        .expect("semver-fallback discovery succeeds")
        .expect("semver-admitted candidate discovered");
        assert_eq!(found.candidate.tag, candidate);
        assert!(
            found.candidate.preview_ordering.is_none(),
            "a missing installed baseline must fall back to SemVer gating"
        );
        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "only the 404 by-tag probe touches the API"
        );
    });
}

#[test]
fn alpha_atom_walk_discovers_alpha_tagged_candidate_with_zero_api_requests() {
    run_async(async {
        let candidate = "v1.4.0-alpha-20261218-cccc3333";
        let installed = "v1.3.0-alpha-20261201-aaaa1111";
        let routes = BTreeMap::from([
            (
                // Alpha accepts any entry, alpha-tagged ones included — the newest
                // alpha-tagged manifest-bearing release is the candidate.
                "/NeuralNomadsAI/CodeNomad/releases.atom".to_string(),
                FreeRoute::ok(atom_feed(&[
                    (candidate, "2026-12-18T09:00:00Z"),
                    (installed, "2026-12-01T09:00:00Z"),
                ])),
            ),
            (
                format!("/NeuralNomadsAI/CodeNomad/releases/download/{candidate}/latest-rune.json"),
                FreeRoute::ok(b"{}"),
            ),
            (
                format!("/NeuralNomadsAI/CodeNomad/releases/download/{installed}/latest-rune.json"),
                FreeRoute::ok(b"{}"),
            ),
        ]);
        let (base, hits) = start_free_server(routes).await;
        let found = github::fetch_release_candidate_with_policy(
            &base,
            "NeuralNomadsAI/CodeNomad",
            "1.3.0-alpha-20261201-aaaa1111",
            UpdateFeed::Alpha,
            true,
            github::ReleaseAssetFilter::Any,
        )
        .await
        .expect("alpha atom walk discovery succeeds")
        .expect("alpha-tagged candidate discovered");
        assert_eq!(found.candidate.tag, "v1.4.0-alpha-20261218-cccc3333");
        assert_eq!(found.candidate.version, "1.4.0-alpha-20261218-cccc3333");
        assert_eq!(
            found.candidate.preview_ordering,
            Some(PreviewOrdering {
                installed_published_at: "2026-12-01T09:00:00Z".into(),
                candidate_published_at: "2026-12-18T09:00:00Z".into(),
            })
        );
        assert_eq!(
            hits.load(Ordering::SeqCst),
            0,
            "alpha atom walk must not touch the API"
        );
    });
}

#[test]
fn alpha_atom_walk_gives_up_probing_past_the_aggregate_deadline() {
    run_async(async {
        // Ten alpha entries whose manifest probes each stall 120 ms: with a 250 ms aggregate
        // probe budget the walk gives up after a few probes instead of scanning the whole
        // feed (a full scan would take 1.2 s), and a walk with no channel match is a Miss
        // the API page walk falls back from — with no match, not one api request is spent.
        let entries: Vec<String> = (0..10)
            .map(|n| format!("v1.3.0-alpha-20261218-{n:04}"))
            .collect();
        let feed = atom_feed(
            &entries
                .iter()
                .map(|tag| (tag.as_str(), "2026-12-17T09:00:00Z"))
                .collect::<Vec<_>>(),
        );
        let mut routes = BTreeMap::from([(
            "/NeuralNomadsAI/CodeNomad/releases.atom".to_string(),
            FreeRoute::ok(feed),
        )]);
        for tag in &entries {
            routes.insert(
                format!("/NeuralNomadsAI/CodeNomad/releases/download/{tag}/latest-rune.json"),
                FreeRoute::stalling_not_found(Duration::from_millis(120)),
            );
        }
        let (base, hits) = start_free_server(routes).await;
        let api_base = url::Url::parse(&base).expect("parse fixture base");
        let client = reqwest::Client::builder()
            .no_proxy()
            .build()
            .expect("build client");
        let current_semver = semver::Version::parse("1.2.0").expect("parse installed version");
        let started = Instant::now();
        let discovery = free::discover(
            &client,
            &api_base,
            "NeuralNomadsAI",
            "CodeNomad",
            "1.2.0",
            &current_semver,
            UpdateFeed::Alpha,
            true,
            github::ReleaseAssetFilter::Any,
            Duration::from_millis(250),
        )
        .await;
        assert!(
            matches!(discovery, free::FreeDiscovery::Miss),
            "the deadline-stranded walk is a miss the API page walk falls back from"
        );
        assert_eq!(
            hits.load(Ordering::SeqCst),
            0,
            "a walk that never matched must not spend api quota"
        );
        assert!(
            started.elapsed() < Duration::from_millis(700),
            "walk must give up well before the 1.2 s full scan, took {:?}",
            started.elapsed()
        );
    });
}

#[test]
fn atom_feed_without_channel_match_falls_back_to_api() {
    run_async(async {
        let routes = BTreeMap::from([
            (
                // Stable-only feed: the preview channel walk finds no complete match
                // (no entry serves a manifest probe) and the API page scan takes over.
                "/NeuralNomadsAI/CodeNomad/releases.atom".to_string(),
                FreeRoute::ok(atom_feed(&[
                    ("v1.3.0", "2026-12-03T11:00:00Z"),
                    ("v1.2.0", "2026-12-01T11:00:00Z"),
                ])),
            ),
            (
                "/repos/NeuralNomadsAI/CodeNomad/releases?per_page=100&page=1".to_string(),
                FreeRoute::ok(preview_release_list("v1.4.0-dev-20261218-cccc3333")),
            ),
        ]);
        let (base, hits) = start_free_server(routes).await;
        let found = github::fetch_release_candidate_with_policy(
            &base,
            "NeuralNomadsAI/CodeNomad",
            "1.2.0-dev-20261101-aaaa1111",
            UpdateFeed::Preview,
            true,
            github::ReleaseAssetFilter::Any,
        )
        .await
        .expect("api fallback succeeds")
        .expect("api fallback candidate");
        assert_eq!(found.candidate.tag, "v1.4.0-dev-20261218-cccc3333");
        assert!(
            hits.load(Ordering::SeqCst) >= 1,
            "a feed without a channel match must fall back to the API"
        );
    });
}
