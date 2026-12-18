use std::sync::Mutex;

use reqwest::{Client, Url};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use super::{
    Monitor, compare_versions,
    fetch::{Offers, latest, latest_stable_only, select_latest},
    version::version,
};
use crate::{config::VERSION, settings::Settings};

#[test]
fn fallback_version_order_matches_collated_prereleases() {
    assert!(compare_versions("v1.2.3-dev-éclair", "1.2.3-dev-z").is_lt());
    assert!(compare_versions("1.2.3-dev-1-next", "1.2.3-dev-1+local").is_lt());
    assert!(compare_versions("1.2.3-dev-10", "1.2.3-dev-2").is_lt());
    assert!(compare_versions("1.2.3", "1.2.3-dev-local").is_gt());
    assert!(compare_versions("1.2.4-dev-local", "1.2.3").is_gt());
}

#[test]
fn alpha_and_preview_selection_never_leaks_alpha_into_preview() {
    let releases = vec![
        json!({
            "tag_name": "v0.21.0-alpha-20261129-08f1a3ea",
            "draft": false,
            "prerelease": true,
            "published_at": "2026-11-29T02:00:00Z",
            "assets": [{"name": "latest-rune.json"}]
        }),
        json!({
            "tag_name": "v0.21.0-dev-20261129-11111111",
            "draft": false,
            "prerelease": true,
            "published_at": "2026-11-29T03:00:00Z",
            "assets": [{"name": "latest.json"}]
        }),
        json!({
            "tag_name": "v0.20.1",
            "draft": false,
            "prerelease": false,
            "published_at": "2026-11-20T00:00:00Z",
            "assets": [{"name": "latest.json"}, {"name": "latest-rune.json"}]
        }),
    ];
    // Alpha prioritizes latest-rune.json over a newer Tauri-only latest.json dev release.
    let alpha = select_latest(&releases, "alpha").expect("alpha release selected");
    assert_eq!(alpha["tag_name"], "v0.21.0-alpha-20261129-08f1a3ea");

    // Preview never picks an -alpha release even if it carries both manifests.
    let preview = select_latest(&releases, "preview").expect("preview release selected");
    assert_eq!(preview["tag_name"], "v0.21.0-dev-20261129-11111111");

    // Stable accepts unified vX.Y.Z releases carrying latest-rune.json (and ignores Tauri-only releases without it).
    let stable = select_latest(&releases, "stable").expect("unified stable release selected");
    assert_eq!(stable["tag_name"], "v0.20.1");
    let tauri_only_stable = vec![json!({
        "tag_name": "v0.20.2",
        "draft": false,
        "prerelease": false,
        "published_at": "2026-11-21T00:00:00Z",
        "assets": [{"name": "latest.json"}]
    })];
    assert!(select_latest(&tauri_only_stable, "stable").is_none());

    // When only an -alpha release exists, preview returns None.
    let alpha_only = vec![json!({
        "tag_name": "v0.21.0-ALPHA.1",
        "draft": false,
        "prerelease": true,
        "published_at": "2026-11-29T02:00:00Z",
        "assets": [{"name": "latest.json"}, {"name": "latest-rune.json"}]
    })];
    assert!(select_latest(&alpha_only, "preview").is_none());
    assert_eq!(select_latest(&alpha_only, "alpha").unwrap()["tag_name"], "v0.21.0-ALPHA.1");
}

#[tokio::test]
async fn latest_reports_alpha_channel_and_excludes_alpha_on_preview() {
    let payload = json!([
        {
            "tag_name": "v9.0.0-alpha-20261129-08f1a3ea",
            "draft": false,
            "prerelease": true,
            "published_at": "2026-11-29T02:00:00Z",
            "html_url": "https://example.invalid/alpha",
            "assets": [{"name": "latest-rune.json"}]
        },
        {
            "tag_name": "v8.9.0-dev-20261128-aaaaaaaa",
            "draft": false,
            "prerelease": true,
            "published_at": "2026-11-28T01:00:00Z",
            "html_url": "https://example.invalid/dev",
            "assets": [{"name": "latest.json"}]
        },
        {
            "tag_name": "v8.0.0",
            "draft": false,
            "prerelease": false,
            "published_at": "2026-11-20T00:00:00Z",
            "html_url": "https://example.invalid/stable",
            "assets": [{"name": "latest.json"}]
        }
    ])
    .to_string();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://127.0.0.1:{}/", listener.local_addr().unwrap().port());
    let server = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut buf = [0u8; 2048];
            let n = socket.read(&mut buf).await.unwrap_or(0);
            let head = String::from_utf8_lossy(&buf[..n]);
            let (status, body) = if head.contains("/releases?per_page=30 ") {
                ("200 OK", payload.as_str())
            } else {
                ("404 Not Found", "{}")
            };
            let reply = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(reply.as_bytes()).await;
        }
    });
    let client = Client::builder().no_proxy().build().unwrap();
    let base = Url::parse(&origin).unwrap();

    let Offers { update: alpha_offer, stable, .. } =
        latest(&client, base.clone(), "NeuralNomadsAI/CodeNomad", "8.0.0", "alpha").await.unwrap();
    let alpha_offer = alpha_offer.unwrap().expect("alpha offer expected");
    assert_eq!(alpha_offer["channel"], "alpha");
    assert_eq!(alpha_offer["version"], "9.0.0-alpha-20261129-08f1a3ea");
    assert_eq!(stable.as_ref().map(|(v, _)| v.as_str()), Some("8.0.0"));

    let Offers { update: preview_offer, .. } =
        latest(&client, base, "NeuralNomadsAI/CodeNomad", "8.0.0", "preview").await.unwrap();
    let preview_offer = preview_offer.unwrap().expect("preview offer expected");
    assert_eq!(preview_offer["channel"], "preview");
    assert_eq!(preview_offer["version"], "8.9.0-dev-20261128-aaaaaaaa");

    server.abort();
}

#[tokio::test]
async fn rune_v_prefix_stripping_alpha_to_stable_offer_and_tauri_isolation() {
    assert_eq!(version("rune-v1.2.1"), "1.2.1");
    assert_eq!(version("rune-V1.2.1"), "1.2.1");
    assert!(compare_versions("rune-v1.2.1", "1.2.1-alpha-20261202-b4e646c6").is_gt());

    let tauri_latest = json!({
        "tag_name": "v1.3.0",
        "draft": false,
        "prerelease": false,
        "published_at": "2026-12-03T12:00:00Z",
        "html_url": "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0",
        "assets": [{"name": "latest.json"}]
    })
    .to_string();
    let with_rune_stable = json!([
        {
            "tag_name": "v1.3.0",
            "draft": false,
            "prerelease": false,
            "published_at": "2026-12-03T12:00:00Z",
            "html_url": "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0",
            "assets": [{"name": "latest.json"}]
        },
        {
            "tag_name": "rune-v1.2.1",
            "draft": false,
            "prerelease": false,
            "published_at": "2026-12-03T10:00:00Z",
            "html_url": "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/rune-v1.2.1",
            "assets": [{"name": "latest-rune.json"}]
        },
        {
            "tag_name": "v1.2.1-alpha-20261202-b4e646c6",
            "draft": false,
            "prerelease": true,
            "published_at": "2026-12-02T10:00:00Z",
            "html_url": "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.1-alpha-20261202-b4e646c6",
            "assets": [{"name": "latest-rune.json"}]
        }
    ])
    .to_string();
    let tauri_only = json!([
        {
            "tag_name": "v1.2.1",
            "draft": false,
            "prerelease": false,
            "published_at": "2026-12-03T10:00:00Z",
            "html_url": "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.1",
            "assets": [{"name": "latest.json"}]
        }
    ])
    .to_string();
    let installed_rune_tag = json!({
        "tag_name": "rune-v1.2.1",
        "draft": false,
        "prerelease": false,
        "published_at": "2026-12-03T11:00:00Z",
        "assets": [{"name": "latest-rune.json"}]
    })
    .to_string();
    let installed_tauri_tag = json!({
        "tag_name": "v1.2.1",
        "draft": false,
        "prerelease": false,
        "published_at": "2026-12-01T00:00:00Z",
        "assets": [{"name": "latest.json"}]
    })
    .to_string();
    let rune_older_alpha = json!([
        {
            "tag_name": "v1.2.1-alpha-20261202-b4e646c6",
            "draft": false,
            "prerelease": true,
            "published_at": "2026-12-02T10:00:00Z",
            "html_url": "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.1-alpha-20261202-b4e646c6",
            "assets": [{"name": "latest-rune.json"}]
        }
    ])
    .to_string();
    let tauri_preview = json!([
        {
            "tag_name": "v0.0.1-dev-fixture",
            "draft": false,
            "prerelease": true,
            "published_at": "2026-12-02T10:00:00Z",
            "html_url": "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v0.0.1-dev-fixture",
            "assets": [{"name": "latest.json"}]
        },
        {
            "tag_name": "v0.0.0",
            "draft": false,
            "prerelease": false,
            "published_at": "2026-12-01T10:00:00Z",
            "html_url": "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v0.0.0",
            "assets": [{"name": "latest.json"}]
        }
    ])
    .to_string();

    let requests = std::sync::Arc::new(Mutex::new(Vec::<String>::new()));
    let req_log = requests.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://127.0.0.1:{}/", listener.local_addr().unwrap().port());
    let server = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut buf = [0u8; 2048];
            let n = socket.read(&mut buf).await.unwrap_or(0);
            let head = String::from_utf8_lossy(&buf[..n]);
            if let Some(target) = head.lines().next().and_then(|line| line.split_whitespace().nth(1)) {
                req_log.lock().unwrap().push(target.to_owned());
            }
            let (status, body) = if head.contains("/repos/NeuralNomadsAI/RuneMix/releases/latest ") {
                ("200 OK", tauri_latest.as_str())
            } else if head.contains("/repos/NeuralNomadsAI/RuneMix/releases?per_page=30 ") {
                ("200 OK", with_rune_stable.as_str())
            } else if head.contains("/repos/NeuralNomadsAI/TauriOnly/releases?per_page=30 ") {
                ("200 OK", tauri_only.as_str())
            } else if head.contains("/repos/NeuralNomadsAI/TagProbe/releases?per_page=30 ") {
                ("200 OK", rune_older_alpha.as_str())
            } else if head.contains("/repos/NeuralNomadsAI/TagProbe/releases/tags/rune-v1.2.1 ") {
                ("200 OK", installed_rune_tag.as_str())
            } else if head.contains("/repos/NeuralNomadsAI/TagProbe/releases/tags/v1.2.1 ") {
                ("200 OK", installed_tauri_tag.as_str())
            } else if head.contains("/repos/NeuralNomadsAI/RateLimited/releases?per_page=30 ") {
                ("200 OK", rune_older_alpha.as_str())
            } else if head.contains("/repos/NeuralNomadsAI/RateLimited/releases/tags/rune-v1.2.1 ") {
                ("503 Service Unavailable", "{}")
            } else if head.contains("/repos/NeuralNomadsAI/RateLimited/releases/tags/v1.2.1 ") {
                ("200 OK", installed_tauri_tag.as_str())
            } else if head.contains("/repos/NeuralNomadsAI/TauriTagLeak/releases?per_page=30 ") {
                ("200 OK", rune_older_alpha.as_str())
            } else if head.contains("/repos/NeuralNomadsAI/TauriTagLeak/releases/tags/v1.2.1 ") {
                ("200 OK", installed_tauri_tag.as_str())
            } else if head.contains("/repos/NeuralNomadsAI/PreviewParity/releases?per_page=30 ") {
                ("200 OK", tauri_preview.as_str())
            } else {
                ("404 Not Found", "{}")
            };
            let reply = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(reply.as_bytes()).await;
        }
    });
    let client = Client::builder().no_proxy().build().unwrap();
    let base = Url::parse(&origin).unwrap();

    // Alpha user upgrades to Stable rune-v1.2.1 (marked rune: true), ignoring Tauri v1.3.0.
    let Offers { update: alpha_offer, stable_rune, .. } =
        latest(&client, base.clone(), "NeuralNomadsAI/RuneMix", "1.2.1-alpha-20261202-b4e646c6", "alpha")
            .await
            .unwrap();
    let alpha_offer = alpha_offer.unwrap().expect("rune-v1.2.1 offer expected for alpha user");
    assert_eq!(alpha_offer["version"], "1.2.1");
    assert_eq!(alpha_offer["tag"], "rune-v1.2.1");
    assert_eq!(alpha_offer["channel"], "stable");
    assert_eq!(alpha_offer["rune"], true);
    assert_eq!(stable_rune.as_ref().map(|v| &v["tag"]), Some(&json!("rune-v1.2.1")));

    // Alpha user never receives a Tauri-only v1.2.1 release without latest-rune.json.
    let Offers { update: tauri_offer, .. } =
        latest(&client, base.clone(), "NeuralNomadsAI/TauriOnly", "1.2.1-alpha-20261202-b4e646c6", "alpha")
            .await
            .unwrap();
    assert!(tauri_offer.unwrap().is_none(), "Tauri-only release without latest-rune.json must be ignored");

    // latest_stable_only discovers rune-v1.2.1 from /releases even when /releases/latest is Tauri v1.3.0,
    // while preserving Tauri v1.3.0 in `support`.
    let (stable_offer, support_stable) =
        latest_stable_only(&client, base.clone(), "NeuralNomadsAI/RuneMix", "1.2.0").await.unwrap();
    let stable_offer = stable_offer.expect("rune-v1.2.1 stable offer expected");
    assert_eq!(stable_offer["version"], "1.2.1");
    assert_eq!(stable_offer["tag"], "rune-v1.2.1");
    assert_eq!(stable_offer["channel"], "stable");
    assert_eq!(stable_offer["rune"], true);
    assert_eq!(support_stable.as_ref().map(|(v, _)| v.as_str()), Some("1.3.0"));

    // Installed stable Rune 1.2.1 probes tags/rune-v1.2.1 before tags/v1.2.1 so an older alpha is not offered.
    let Offers { update: probed_offer, .. } =
        latest(&client, base.clone(), "NeuralNomadsAI/TagProbe", "1.2.1", "alpha").await.unwrap();
    assert!(probed_offer.unwrap().is_none(), "tags/rune-v1.2.1 timestamp must beat older alpha");

    // Transient/rate-limit failure on tags/rune-v1.2.1 fails closed without probing tags/v1.2.1.
    requests.lock().unwrap().clear();
    let rate_limited = latest(&client, base.clone(), "NeuralNomadsAI/RateLimited", "1.2.1", "alpha").await;
    assert!(rate_limited.is_err(), "HTTP 503 on tags/rune-v1.2.1 must fail closed");
    let probed_paths = requests.lock().unwrap().clone();
    assert!(
        probed_paths.iter().any(|p| p == "/repos/NeuralNomadsAI/RateLimited/releases/tags/rune-v1.2.1"),
        "expected tags/rune-v1.2.1 probe: {probed_paths:?}"
    );
    assert!(
        !probed_paths.iter().any(|p| p == "/repos/NeuralNomadsAI/RateLimited/releases/tags/v1.2.1"),
        "must not probe tags/v1.2.1 after non-404 error: {probed_paths:?}"
    );

    // When tags/rune-v1.2.1 is 404 and tags/v1.2.1 is Tauri-only (no latest-rune.json),
    // alpha must not accept Tauri's earlier timestamp and falsely offer an older alpha.
    let Offers { update: leak_offer, .. } =
        latest(&client, base.clone(), "NeuralNomadsAI/TauriTagLeak", "1.2.1", "alpha").await.unwrap();
    assert!(leak_offer.unwrap().is_none(), "Tauri-only tags/v1.2.1 timestamp must not leak into alpha");

    // Preview feed with Tauri-only latest.json keeps exact Node parity (probes tags/v* only, never tags/rune-v*).
    // The free releases.atom probe precedes the API walk; this fixture 404s it into the fallback.
    requests.lock().unwrap().clear();
    let _ = latest(&client, base, "NeuralNomadsAI/PreviewParity", "0.1.0", "preview").await.unwrap();
    let preview_paths = requests.lock().unwrap().clone();
    assert_eq!(
        preview_paths,
        vec![
            "/NeuralNomadsAI/PreviewParity/releases.atom",
            "/repos/NeuralNomadsAI/PreviewParity/releases?per_page=30",
            "/repos/NeuralNomadsAI/PreviewParity/releases/tags/v0.1.0",
        ]
    );

    server.abort();
}

#[tokio::test]
async fn latest_preserves_stable_rune_offer_from_latest_endpoint_and_falls_back_empty_html_url() {
    let list_payload = json!([
        {
            "tag_name": "v9.0.0-dev-20261208-aaaaaaaa",
            "draft": false,
            "prerelease": true,
            "published_at": "2026-12-08T01:00:00Z",
            "html_url": "",
            "assets": [{"name": "latest-rune.json"}]
        }
    ])
    .to_string();
    let latest_payload = json!({
        "tag_name": "v8.5.0",
        "draft": false,
        "prerelease": false,
        "published_at": "2026-11-20T00:00:00Z",
        "html_url": "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v8.5.0",
        "assets": [{"name": "latest-rune.json"}]
    })
    .to_string();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://127.0.0.1:{}/", listener.local_addr().unwrap().port());
    let server = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut buf = [0u8; 2048];
            let n = socket.read(&mut buf).await.unwrap_or(0);
            let head = String::from_utf8_lossy(&buf[..n]);
            let (status, body) = if head.contains("/releases?per_page=30 ") {
                ("200 OK", list_payload.as_str())
            } else if head.contains("/releases/latest ") {
                ("200 OK", latest_payload.as_str())
            } else {
                ("404 Not Found", "{}")
            };
            let reply = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(reply.as_bytes()).await;
        }
    });
    let client = Client::builder().no_proxy().build().unwrap();
    let base = Url::parse(&origin).unwrap();

    let Offers { update: preview_offer, stable, stable_rune, .. } =
        latest(&client, base, "NeuralNomadsAI/CodeNomad", "8.0.0", "preview").await.unwrap();
    let preview_offer = preview_offer.unwrap().expect("preview offer expected");
    assert_eq!(
        preview_offer["url"],
        "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v9.0.0-dev-20261208-aaaaaaaa"
    );
    assert_eq!(stable.as_ref().map(|(v, _)| v.as_str()), Some("8.5.0"));
    let stable_rune = stable_rune.expect("stable Rune offer from /releases/latest must be preserved");
    assert_eq!(stable_rune["version"], "8.5.0");
    assert_eq!(stable_rune["rune"], true);

    server.abort();
}

#[test]
fn switching_to_stable_surfaces_cached_rune_offer_or_marks_stable_due_immediately() {
    let dir = crate::shared::test_dir("releases-set-feed");
    std::fs::create_dir_all(&dir).unwrap();
    let config_path = dir.join("config.yaml");
    std::fs::write(&config_path, "server:\n  updateFeed: alpha\n").unwrap();
    let settings = Settings::new(crate::settings::document::Location::resolve(config_path.to_str().unwrap()));
    let monitor = Monitor::new(&settings);

    // Before any fetch completes (and with none in flight), switching alpha -> stable marks stable_due
    // immediately instead of stalling for the 15-minute poll interval.
    monitor.set_feed("stable");
    {
        let state = monitor.state.lock().unwrap();
        assert_eq!(state.feed, "stable");
        assert!(state.stable_due);
        assert_eq!(state.update, Some(Value::Null));
    }

    // Once a fetch has populated latest_stable_rune, switching alpha -> stable surfaces runeUpdate
    // immediately without firing a redundant stable request.
    monitor.set_feed("alpha");
    let cached_offer = json!({
        "version": "1.2.1",
        "tag": "rune-v1.2.1",
        "channel": "stable",
        "rune": true,
        "url": "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/rune-v1.2.1"
    });
    {
        let mut state = monitor.state.lock().unwrap();
        state.latest_stable_rune = Some(cached_offer.clone());
        state.stable_checked = true;
    }
    monitor.set_feed("stable");
    let (feed, update, rune_update, _) = monitor.snapshot();
    assert_eq!(feed, "stable");
    assert_eq!(update, Some(Value::Null));
    assert_eq!(rune_update, Some(cached_offer));
    assert!(!monitor.state.lock().unwrap().stable_due);

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn update_feed_caches_config_stamp_and_reloads_on_external_changes() {
    let dir = crate::shared::test_dir("releases-config-stamp");
    std::fs::create_dir_all(&dir).unwrap();
    let config_path = dir.join("config.yaml");
    let settings = Settings::new(crate::settings::document::Location::resolve(config_path.to_str().unwrap()));
    let monitor = Monitor::new(&settings);
    let default_feed = crate::meta::resolve_update_feed(None, VERSION);
    assert_eq!(monitor.snapshot().0, default_feed);

    // Unchanged missing config hits the stamp cache without acquiring settings.write.
    {
        let _guard = settings.lock_write_for_test();
        monitor.update_feed(&settings);
    }
    assert_eq!(monitor.snapshot().0, default_feed);

    // Creating config.yaml externally invalidates Missing -> Present and reloads the feed.
    std::fs::write(&config_path, "server:\n  updateFeed: alpha\n").unwrap();
    monitor.update_feed(&settings);
    assert_eq!(monitor.snapshot().0, "alpha");
    {
        let _guard = settings.lock_write_for_test();
        monitor.update_feed(&settings);
    }

    // External edit changes length/mtime and reloads immediately.
    std::fs::write(&config_path, "server:\n  updateFeed: preview\n").unwrap();
    monitor.update_feed(&settings);
    assert_eq!(monitor.snapshot().0, "preview");

    // Internal commit recorded via record_feed stays cached on the next /api/meta read.
    std::fs::write(&config_path, "server:\n  updateFeed: stable\n").unwrap();
    monitor.record_feed("stable", &config_path);
    assert_eq!(monitor.snapshot().0, "stable");
    {
        let _guard = settings.lock_write_for_test();
        monitor.update_feed(&settings);
    }

    // Deleting config.yaml externally reverts to the default feed and caches Missing.
    std::fs::remove_file(&config_path).unwrap();
    monitor.update_feed(&settings);
    assert_eq!(monitor.snapshot().0, default_feed);
    {
        let _guard = settings.lock_write_for_test();
        monitor.update_feed(&settings);
    }

    let _ = std::fs::remove_dir_all(dir);
}
