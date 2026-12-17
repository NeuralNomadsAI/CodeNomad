use std::{fs, sync::Arc, time::Duration};

use axum::{Json, Router, extract::State, http::StatusCode, routing::get};
use reqwest::{Client, Url};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::{Monitor, fetch::latest, run_with_base};
use crate::{config::VERSION, settings::Settings};

fn release(version: &str, day: u8, manifest: &str) -> Value {
    json!({
        "tag_name": format!("v{version}"), "draft": false, "prerelease": version.contains('-'),
        "published_at": format!("2026-01-0{day}T00:00:00Z"), "assets": [{"name":manifest}]
    })
}

async fn serve(routes: Router) -> (Url, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    (base, tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() }))
}

#[tokio::test]
async fn preview_refreshes_each_offer_despite_the_other_tag_failing() {
    let dir = crate::shared::test_dir("install-tags");
    let monitor = Monitor::new(&Settings::new(crate::settings::document::Location::resolve(dir.to_str().unwrap())));
    monitor.set_feed("preview");
    let client = Client::builder().no_proxy().build().unwrap();
    for (version, legacy, rune) in [("1.1.0", true, true), ("1.1.1", false, true), ("1.1.2", true, false)] {
        let page =
            vec![release(version, 4, "latest.json"), release(&format!("{version}-dev.1"), 3, "latest-rune.json")];
        let routes = Router::new()
            .route("/repos/test/install/releases", get(async move || Json(page)))
            .route(
                "/repos/test/install/releases/tags/v1.2.1",
                get(async move || {
                    legacy.then(|| Json(release("1.2.1", 1, "latest.json"))).ok_or(StatusCode::SERVICE_UNAVAILABLE)
                }),
            )
            .route(
                "/repos/test/install/releases/tags/rune-v1.2.1",
                get(async move || {
                    let mut tag = release("1.2.1", 2, "latest-rune.json");
                    tag["tag_name"] = json!("rune-v1.2.1");
                    rune.then_some(Json(tag)).ok_or(StatusCode::INTERNAL_SERVER_ERROR)
                }),
            );
        let (base, server) = serve(routes).await;
        let offers = latest(&client, base, "test/install", "1.2.1", "preview").await.unwrap();
        server.abort();
        monitor.state.lock().unwrap().apply_updates(offers.update, offers.rune_update);
        let (_, update, compatible, _) = monitor.snapshot();
        assert_eq!(update.unwrap()["version"], if legacy { version } else { "1.1.0" });
        assert_eq!(compatible.unwrap()["version"], format!("{}-dev.1", if rune { version } else { "1.1.1" }));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn preview_finds_the_first_compatible_page_and_bounds_the_scan() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let client = Client::builder().no_proxy().build().unwrap();
    for found in [true, false] {
        let hits = Arc::new(AtomicUsize::new(0));
        let requests = hits.clone();
        let routes = Router::new().route(
            "/repos/test/install/releases",
            get(async move |uri: axum::http::Uri| {
                requests.fetch_add(1, Ordering::Relaxed);
                let mut list = vec![release("2.0.0-alpha.1", 5, "latest-rune.json"); 30];
                match uri.query().unwrap() {
                    "per_page=30" => list[0] = release("9.9.9", 4, "latest.json"),
                    "per_page=30&page=2" if found => {
                        list[0] = release("1.2.9-dev.2", 3, "latest-rune.json");
                        list[1] = release("1.3.0-dev.1", 2, "latest-rune.json");
                    }
                    _ => {}
                }
                Json(list)
            }),
        );
        let (base, server) = serve(routes).await;
        let offers = latest(&client, base, "test/install", "1.3.0-dev.1", "preview").await.unwrap();
        server.abort();
        assert_eq!(hits.load(Ordering::Relaxed), if found { 2 } else { 20 });
        assert_eq!(offers.update.unwrap().unwrap()["version"], "9.9.9");
        let rune = offers.rune_update.unwrap();
        assert_eq!(rune.as_ref().and_then(|r| r["version"].as_str()), found.then_some("1.2.9-dev.2"));
    }
}

#[tokio::test]
async fn preview_keeps_rune_offer_when_a_newer_legacy_release_is_listed() {
    let dir = crate::shared::test_dir("install-feed");
    fs::write(dir.join("config.yaml"), "server:\n  updateFeed: preview\n").unwrap();
    let binary = dir.join("unavailable");
    // Preview follows publication order even when the compatible release is lower by SemVer.
    let rune = "0.0.1-dev.2";
    let mut list = vec![
        release("9.9.9-alpha.1", 5, "latest-rune.json"),
        release(VERSION, 2, "latest-rune.json"),
        release(rune, 3, "latest-rune.json"),
        release("8.0.0", 1, "latest-rune.json"),
    ];
    for mixed in [false, true] {
        if mixed {
            list.insert(0, release("9.9.9", 4, "latest.json"));
        }
        let page = list.clone();
        let routes = Router::new().route("/repos/test/install/releases", get(async move || Json(page)));
        let (base, server) = serve(routes).await;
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
        let monitor = tokio::spawn(run_with_base(app.clone(), stop.clone(), base, "test/install".into()));
        tokio::time::timeout(Duration::from_secs(3), async {
            while app.releases.snapshot().1.is_none() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let Json(meta) = super::super::read(State(app.clone()), None, None, None, None).await;
        assert_eq!(meta["updateFeed"], "preview");
        if mixed {
            assert_eq!(meta["update"]["version"], "9.9.9");
            assert!(meta["update"].get("rune").is_none());
            assert_eq!(meta["runeUpdate"]["version"], rune);
            assert_eq!(meta["runeUpdate"]["rune"], true);
            app.releases.set_feed("stable");
            let (_, update, stable, _) = app.releases.snapshot();
            assert_eq!(update, Some(Value::Null));
            assert_eq!(stable.unwrap()["version"], "8.0.0");
            app.releases.set_feed("alpha");
            assert_eq!(app.releases.snapshot().2, None);
        } else {
            assert_eq!(meta["update"]["version"], rune);
            assert_eq!(meta["update"]["rune"], true);
            assert!(meta.get("runeUpdate").is_none());
        }
        stop.cancel();
        monitor.await.unwrap();
        server.abort();
    }
    fs::remove_dir_all(dir).unwrap();
}
