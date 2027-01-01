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

use super::{
    UpdateFeed,
    github::{self, ReleaseAssetFilter},
    manifest::ios_ipa_name,
};

const REPO: &str = "NeuralNomadsAI/CodeNomad";

fn run_async<F: std::future::Future<Output = ()>>(future: F) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("build test runtime")
        .block_on(future);
}

#[derive(Clone)]
struct Route {
    status: &'static str,
    location: Option<String>,
    body: Vec<u8>,
}

impl Route {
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
}

async fn start_server(routes: BTreeMap<String, Route>) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind ios test server");
    let addr = listener.local_addr().expect("local addr");
    let routes = Arc::new(routes);
    let api_hits = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&api_hits);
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
                let route = routes.get(target).cloned().unwrap_or(Route {
                    status: "404 Not Found",
                    location: None,
                    body: b"{}".to_vec(),
                });
                let mut header = format!(
                    "HTTP/1.1 {}\r\nContent-Length: {}\r\nConnection: close\r\n",
                    route.status,
                    route.body.len()
                );
                if let Some(location) = &route.location {
                    header.push_str(&format!("Location: {location}\r\n"));
                }
                header.push_str("\r\n");
                let _ = socket.write_all(header.as_bytes()).await;
                let _ = socket.write_all(&route.body).await;
            });
        }
    });
    (format!("http://{addr}"), api_hits)
}

fn atom_feed(entries: &[(&str, &str)]) -> Vec<u8> {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <feed xmlns=\"http://www.w3.org/2005/Atom\">\n",
    );
    for (tag, updated) in entries {
        xml.push_str(&format!(
            "<entry>\n\
             <id>tag:github.com,2008:https://github.com/{REPO}/releases/tag/{tag}</id>\n\
             <updated>{updated}</updated>\n\
             <link rel=\"alternate\" type=\"text/html\" href=\"https://github.com/{REPO}/releases/tag/{tag}\"/>\n\
             <title>{tag}</title>\n\
             </entry>\n"
        ));
    }
    xml.push_str("</feed>");
    xml.into_bytes()
}

#[test]
fn stable_ios_free_path_accepts_unsigned_ipa_without_signature_and_skips_api() {
    run_async(async {
        let ipa = ios_ipa_name("1.3.0");
        let routes = BTreeMap::from([
            (
                format!("/{REPO}/releases/latest"),
                Route::redirect(format!("/{REPO}/releases/tag/rune-v1.3.0")),
            ),
            (
                format!("/{REPO}/releases/tag/rune-v1.3.0"),
                Route::ok("release page"),
            ),
            (
                format!("/{REPO}/releases/download/rune-v1.3.0/latest-rune.json"),
                Route::ok("{}"),
            ),
            (
                format!("/{REPO}/releases/download/rune-v1.3.0/{ipa}"),
                Route::ok("ipa bytes"),
            ),
        ]);
        let (base, api_hits) = start_server(routes).await;
        let found = github::fetch_release_candidate_with_policy(
            &base,
            REPO,
            "1.2.0",
            UpdateFeed::Stable,
            true,
            ReleaseAssetFilter::IosIpa,
        )
        .await
        .expect("ios stable discovery succeeds")
        .expect("ios stable candidate found");
        assert_eq!(found.candidate.version, "1.3.0");
        assert_eq!(
            found.release_url,
            format!("https://github.com/{REPO}/releases/tag/rune-v1.3.0")
        );
        assert_eq!(
            found.candidate.ios_ipa_url(REPO).unwrap().as_str(),
            format!("https://github.com/{REPO}/releases/download/rune-v1.3.0/{ipa}")
        );
        assert_eq!(api_hits.load(Ordering::SeqCst), 0);

        let current = github::fetch_release_candidate_with_policy(
            &base,
            REPO,
            "1.3.0",
            UpdateFeed::Stable,
            true,
            ReleaseAssetFilter::IosIpa,
        )
        .await
        .expect("ios up-to-date check succeeds");
        assert!(current.is_none());
        assert_eq!(api_hits.load(Ordering::SeqCst), 0);
    });
}

#[test]
fn stable_ios_falls_back_to_api_and_skips_newer_release_without_ipa() {
    run_async(async {
        let older_ipa = ios_ipa_name("1.2.5");
        let list = serde_json::to_vec(&serde_json::json!([
            {
                "tag_name": "rune-v1.3.0",
                "draft": false,
                "prerelease": false,
                "published_at": "2026-12-20T10:00:00Z",
                "assets": [{"name": "latest-rune.json"}]
            },
            {
                "tag_name": "rune-v1.2.5",
                "draft": false,
                "prerelease": false,
                "published_at": "2026-12-10T10:00:00Z",
                "assets": [{"name": "latest-rune.json"}, {"name": older_ipa}]
            }
        ]))
        .unwrap();
        let routes = BTreeMap::from([
            (
                format!("/{REPO}/releases/latest"),
                Route::redirect(format!("/{REPO}/releases/tag/rune-v1.3.0")),
            ),
            (
                format!("/{REPO}/releases/tag/rune-v1.3.0"),
                Route::ok("release page"),
            ),
            (
                format!("/{REPO}/releases/download/rune-v1.3.0/latest-rune.json"),
                Route::ok("{}"),
            ),
            (
                format!("/repos/{REPO}/releases?per_page=100&page=1"),
                Route::ok(list),
            ),
        ]);
        let (base, api_hits) = start_server(routes).await;
        let found = github::fetch_release_candidate_with_policy(
            &base,
            REPO,
            "1.2.0",
            UpdateFeed::Stable,
            true,
            ReleaseAssetFilter::IosIpa,
        )
        .await
        .expect("ios stable fallback succeeds")
        .expect("older ipa release selected");
        assert_eq!(found.candidate.version, "1.2.5");
        assert_eq!(api_hits.load(Ordering::SeqCst), 1);
    });
}

#[test]
fn preview_ios_excludes_alpha_and_skips_preview_without_ipa() {
    run_async(async {
        let preview_ipa = ios_ipa_name("1.2.0-dev-20261215-090000-bbbb2222");
        let alpha_ipa = ios_ipa_name("1.3.0-alpha-20261222-090000-cccc3333");
        let routes = BTreeMap::from([
            (
                format!("/{REPO}/releases.atom"),
                Route::ok(atom_feed(&[
                    (
                        "v1.3.0-alpha-20261222-090000-cccc3333",
                        "2026-12-22T09:00:00Z",
                    ),
                    (
                        "v1.2.0-dev-20261220-090000-dddd4444",
                        "2026-12-20T09:00:00Z",
                    ),
                    (
                        "v1.2.0-dev-20261215-090000-bbbb2222",
                        "2026-12-15T09:00:00Z",
                    ),
                    (
                        "v1.2.0-dev-20261201-090000-aaaa1111",
                        "2026-12-01T09:00:00Z",
                    ),
                ])),
            ),
            (
                format!(
                    "/{REPO}/releases/download/v1.3.0-alpha-20261222-090000-cccc3333/latest-rune.json"
                ),
                Route::ok("{}"),
            ),
            (
                format!(
                    "/{REPO}/releases/download/v1.3.0-alpha-20261222-090000-cccc3333/{alpha_ipa}"
                ),
                Route::ok("ipa"),
            ),
            (
                format!(
                    "/{REPO}/releases/download/v1.2.0-dev-20261220-090000-dddd4444/latest-rune.json"
                ),
                Route::ok("{}"),
            ),
            (
                format!(
                    "/{REPO}/releases/download/v1.2.0-dev-20261215-090000-bbbb2222/latest-rune.json"
                ),
                Route::ok("{}"),
            ),
            (
                format!(
                    "/{REPO}/releases/download/v1.2.0-dev-20261215-090000-bbbb2222/{preview_ipa}"
                ),
                Route::ok("ipa"),
            ),
            (
                format!(
                    "/{REPO}/releases/download/v1.2.0-dev-20261201-090000-aaaa1111/latest-rune.json"
                ),
                Route::ok("{}"),
            ),
        ]);
        let (base, api_hits) = start_server(routes).await;
        let found = github::fetch_release_candidate_with_policy(
            &base,
            REPO,
            "1.2.0-dev-20261201-090000-aaaa1111",
            UpdateFeed::Preview,
            true,
            ReleaseAssetFilter::IosIpa,
        )
        .await
        .expect("ios preview discovery succeeds")
        .expect("preview ipa candidate selected");
        assert_eq!(
            found.candidate.version,
            "1.2.0-dev-20261215-090000-bbbb2222"
        );
        assert_eq!(api_hits.load(Ordering::SeqCst), 0);
    });
}

#[test]
fn alpha_ios_includes_alpha_and_skips_entries_without_ipa() {
    run_async(async {
        let alpha_ipa = ios_ipa_name("1.3.0-alpha-20261218-090000-bbbb2222");
        let routes = BTreeMap::from([
            (
                format!("/{REPO}/releases.atom"),
                Route::ok(atom_feed(&[
                    (
                        "v1.3.0-alpha-20261222-090000-cccc3333",
                        "2026-12-22T09:00:00Z",
                    ),
                    (
                        "v1.3.0-alpha-20261218-090000-bbbb2222",
                        "2026-12-18T09:00:00Z",
                    ),
                    (
                        "v1.3.0-alpha-20261201-090000-aaaa1111",
                        "2026-12-01T09:00:00Z",
                    ),
                ])),
            ),
            (
                format!(
                    "/{REPO}/releases/download/v1.3.0-alpha-20261222-090000-cccc3333/latest-rune.json"
                ),
                Route::ok("{}"),
            ),
            (
                format!(
                    "/{REPO}/releases/download/v1.3.0-alpha-20261218-090000-bbbb2222/latest-rune.json"
                ),
                Route::ok("{}"),
            ),
            (
                format!(
                    "/{REPO}/releases/download/v1.3.0-alpha-20261218-090000-bbbb2222/{alpha_ipa}"
                ),
                Route::ok("ipa"),
            ),
            (
                format!(
                    "/{REPO}/releases/download/v1.3.0-alpha-20261201-090000-aaaa1111/latest-rune.json"
                ),
                Route::ok("{}"),
            ),
        ]);
        let (base, api_hits) = start_server(routes).await;
        let found = github::fetch_release_candidate_with_policy(
            &base,
            REPO,
            "1.3.0-alpha-20261201-090000-aaaa1111",
            UpdateFeed::Alpha,
            true,
            ReleaseAssetFilter::IosIpa,
        )
        .await
        .expect("ios alpha discovery succeeds")
        .expect("alpha ipa candidate selected");
        assert_eq!(
            found.candidate.version,
            "1.3.0-alpha-20261218-090000-bbbb2222"
        );
        assert_eq!(api_hits.load(Ordering::SeqCst), 0);
    });
}

#[test]
fn preview_ios_api_fallback_skips_page_without_ipa() {
    run_async(async {
        let installed = "1.2.0-dev-20261201-090000-aaaa1111";
        let target = "1.2.0-dev-20261215-090000-bbbb2222";
        let ipa = ios_ipa_name(target);
        let page1: Vec<serde_json::Value> = (0..100)
            .map(|i| {
                serde_json::json!({
                    "tag_name": format!("v1.2.0-dev-20261220-{i:06}-dddd4444"),
                    "draft": false,
                    "prerelease": true,
                    "published_at": "2026-12-20T09:00:00Z",
                    "assets": [{"name": "latest-rune.json"}]
                })
            })
            .collect();
        let page2 = serde_json::json!([
            {
                "tag_name": format!("v{target}"),
                "draft": false,
                "prerelease": true,
                "published_at": "2026-12-15T09:00:00Z",
                "assets": [{"name": "latest-rune.json"}, {"name": ipa}]
            },
            {
                "tag_name": format!("v{installed}"),
                "draft": false,
                "prerelease": true,
                "published_at": "2026-12-01T09:00:00Z",
                "assets": [{"name": "latest-rune.json"}]
            }
        ]);
        let routes = BTreeMap::from([
            (
                format!("/repos/{REPO}/releases?per_page=100&page=1"),
                Route::ok(serde_json::to_vec(&page1).unwrap()),
            ),
            (
                format!("/repos/{REPO}/releases?per_page=100&page=2"),
                Route::ok(serde_json::to_vec(&page2).unwrap()),
            ),
        ]);
        let (base, api_hits) = start_server(routes).await;
        let found = github::fetch_release_candidate_with_policy(
            &base,
            REPO,
            installed,
            UpdateFeed::Preview,
            true,
            ReleaseAssetFilter::IosIpa,
        )
        .await
        .expect("ios preview api fallback succeeds")
        .expect("page 2 ipa candidate selected");
        assert_eq!(found.candidate.version, target);
        assert_eq!(api_hits.load(Ordering::SeqCst), 2);
    });
}
