//! `GET /api/meta`: the server identity, its listeners and capabilities.
pub(crate) mod releases;
use std::path::Path;

use axum::{Extension, Json, Router, extract::State, routing::get};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{Shared, auth::tls, bench, config};

/// CodeNomad `meta-contract.ts`.
const API_CONTRACT: u32 = 1;

pub fn routes() -> Router<Shared> {
    Router::new().route("/api/meta", get(read))
}

async fn read(
    State(app): State<Shared>,
    channel: Option<Extension<tls::Channel>>,
    browser: Option<Extension<crate::auth::remote::BrowserDevice>>,
    device: Option<Extension<crate::auth::remote::DeviceAdmission>>,
    server_admin: Option<Extension<crate::auth::remote::ServerAdmin>>,
) -> Json<Value> {
    let mut meta = app.meta.clone();
    app.releases.update_feed(&app.settings);
    let (feed, update, rune_update, latest_stable) = app.releases.snapshot();
    meta["updateFeed"] = json!(feed);
    if let Some(update) = update {
        meta["update"] = update;
    }
    if let Some(rune_update) = rune_update {
        meta["runeUpdate"] = rune_update;
    }
    if let Some((version, url)) = latest_stable {
        meta["support"] = json!({
            "supported": true,
            "latestServerVersion": version,
            "latestServerUrl": url,
        });
    }
    if app.temporary_workspaces.is_some()
        && let Some(caps) = meta.get_mut("capabilities").and_then(Value::as_array_mut)
        && !caps.iter().any(|c| c == "temporary-workspaces")
    {
        caps.push(json!("temporary-workspaces"));
    }
    if let Some(Extension(channel)) = &channel {
        meta["localRequest"] = json!(false);
        meta["sidecarsAllowed"] =
            json!(browser.is_some() && crate::auth::remote::direct_sidecars_allowed(&app, channel));
        let servers = browser.is_some() && crate::previews::backend::enabled(&app);
        (meta["serversUsable"], meta["serversManageable"], meta["secretEntryAllowed"]) =
            (json!(servers), json!(servers), json!(servers));
        if app.devices.as_ref().is_none_or(|devices| !devices.lock().unwrap().previews_allowed_for_remote()) {
            meta["previewsUnavailable"] = json!(true);
        }
        if server_admin.is_none() {
            crate::auth::remote::strip_server_admin_meta(&mut meta);
        }
    }
    if device.is_some()
        && channel.as_ref().is_some_and(|channel| crate::auth::devices::approval::enabled(&app, &channel.0))
        && let Some(capabilities) = meta["capabilities"].as_array_mut()
    {
        capabilities.push(json!("device-approval"));
    }
    Json(meta)
}

pub fn document(
    server_id: Option<Uuid>,
    port: u16,
    root: &Path,
    tls: Option<&tls::Listener>,
    ui: Value,
    host_locked: bool,
) -> Result<Value, Box<dyn std::error::Error>> {
    let mut capabilities = vec![
        "workspaces",
        "events",
        "workspace-files",
        "workspace-git",
        "linked-worktrees",
        "force-worktree-delete",
        "workspace-clone",
        "history-search",
        "history-prefetch",
        "background-shells",
        "config-files",
        "previews",
        "sidecars",
        "service-usage",
        "provider-usage",
        "plugin-controls",
        "integrations",
        "websearch-settings",
        "image-settings",
        "remote-control",
        "device-tabs",
        "device-tab-windows",
        "saved-profile-open",
        "opencode-admin",
        "settings-atomic-patches",
        "conversation-permissions",
        "session-goals",
        "speech",
    ];
    if config::serve() || bench::missions_run() {
        capabilities.push("missions");
    }
    let self_update = crate::host::upgrade::capability();
    if self_update["supported"] == true {
        capabilities.push("server-self-update");
    }
    if crate::host::upgrade::restart_supported() {
        capabilities.push("server-restart");
    }
    let mut meta = json!({
        "apiContract": API_CONTRACT, "capabilities": capabilities,
        "localUrl": format!("http://127.0.0.1:{port}"), "localPort": port, "host": "127.0.0.1",
        "listeningMode": "local", "hostLabel": "127.0.0.1", "eventsUrl": "/api/events", "workspaceRoot": root,
        "addresses": [], "localRequest": true, "sidecarsAllowed": true,
        "serversUsable": true, "serversManageable": true, "secretEntryAllowed": true,
        "system": { "platform": if cfg!(windows) { "win32" } else { std::env::consts::OS },
            "arch": if cfg!(target_arch = "x86_64") { "x64" } else { std::env::consts::ARCH } },
        "serverVersion": config::VERSION, "ui": ui
    });
    if let Some(name) = crate::shared::os_name::read() {
        meta["system"]["name"] = json!(name);
    }
    if let Some(hostname) = crate::shared::os_name::hostname() {
        meta["system"]["hostname"] = json!(hostname);
    }
    meta["serverSelfUpdate"] = self_update;
    if let Some(server_id) = server_id {
        meta["serverId"] = json!(server_id);
    }
    if host_locked {
        meta["listeningLocked"] = json!(true);
    }
    if let Some(tls) = tls {
        let address = tls.socket.local_addr()?;
        meta["remoteUrl"] = json!(tls.origin);
        meta["remotePort"] = json!(address.port());
        meta["tlsFingerprint"] = json!(tls.fingerprint);
        meta["addresses"] = json!(tls.addresses);
        // The remote listener's interface, as `serverMeta.host` and `listeningMode` follow it.
        if !address.ip().is_loopback() {
            (meta["host"], meta["hostLabel"], meta["listeningMode"]) =
                (json!(address.ip()), json!(address.ip()), json!("all"));
        }
    }
    Ok(meta)
}

/// Attaches HTTPS port lock and fallback telemetry to the `/api/meta` document.
pub fn attach_remote_port_policy(meta: &mut Value, has_tls: bool, locked: bool, requested_port: Option<u16>) {
    if !has_tls {
        return;
    }
    if locked {
        meta["remotePortLocked"] = json!(true);
    }
    if let (Some(requested), Some(actual)) = (requested_port, meta["remotePort"].as_u64())
        && actual != u64::from(requested)
    {
        meta["remotePortFallbackFrom"] = json!(requested);
    }
}

/// `resolveUpdateFeed`: the saved feed, else the installed build's label.
pub(crate) fn update_feed(server: &crate::settings::document::Doc) -> &'static str {
    resolve_update_feed(server.get("updateFeed").and_then(Value::as_str), config::VERSION)
}

pub(crate) use crate::config::resolve_update_feed;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    const CONTRACT_CAPABILITIES: &[&str] = &[
        "workspaces",
        "workspace-files",
        "workspace-git",
        "events",
        "linked-worktrees",
        "force-worktree-delete",
        "workspace-clone",
        "temporary-workspaces",
        "missions",
        "conversation-permissions",
        "session-goals",
        "history-search",
        "history-prefetch",
        "background-shells",
        "plugin-controls",
        "integrations",
        "websearch-settings",
        "image-settings",
        "provider-usage",
        "service-usage",
        "speech",
        "previews",
        "sidecars",
        "remote-control",
        "device-tabs",
        "device-tab-windows",
        "saved-profile-open",
        "opencode-admin",
        "config-files",
        "settings-atomic-patches",
        "server-self-update",
        "server-restart",
    ];

    fn write_stub_cli(dir: &Path) -> String {
        #[cfg(windows)]
        {
            let script = dir.join("fake-opencode.cmd");
            std::fs::write(
                &script,
                "@echo off\r\n(echo invoked)>\"%~dp0stub-invoked.txt\"\r\necho stub-opencode-unavailable 1>&2\r\nexit /b 1\r\n",
            )
            .unwrap();
            script.to_string_lossy().into_owned()
        }
        #[cfg(not(windows))]
        {
            use std::os::unix::fs::PermissionsExt;
            let script = dir.join("fake-opencode");
            let marker = dir.join("stub-invoked.txt");
            std::fs::write(
                &script,
                format!(
                    "#!/bin/sh\necho invoked > '{}'\necho stub-opencode-unavailable >&2\nexit 1\n",
                    marker.display()
                ),
            )
            .unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
            script.to_string_lossy().into_owned()
        }
    }

    #[test]
    fn document_omits_server_id_when_unavailable() {
        let root = std::env::temp_dir();
        let without = document(None, 9899, &root, None, json!({}), false).unwrap();
        assert!(without.get("serverId").is_none());

        let id = Uuid::new_v4();
        let with = document(Some(id), 9899, &root, None, json!({}), false).unwrap();
        assert_eq!(with["serverId"], json!(id));
    }

    #[test]
    #[cfg(windows)]
    fn document_contains_the_windows_product_and_build() {
        let doc = document(None, 9899, &std::env::temp_dir(), None, json!({}), false).unwrap();
        let name = doc["system"]["name"].as_str().expect("Windows name");
        let (product, version) = name.strip_suffix(')').and_then(|s| s.rsplit_once(" (")).unwrap();
        assert!(product.starts_with("Windows"), "{name}");
        assert_eq!(version.split('.').filter(|part| part.parse::<u32>().is_ok()).count(), 3, "{name}");
    }

    #[test]
    fn resolve_update_feed_supports_alpha_preview_and_stable() {
        assert_eq!(resolve_update_feed(None, "0.20.1"), "stable");
        assert_eq!(resolve_update_feed(None, "0.20.1-dev-20261129-08f1a3ea"), "preview");
        assert_eq!(resolve_update_feed(None, "0.20.1-DEV.1"), "preview");
        assert_eq!(resolve_update_feed(None, "0.20.1-alpha-20261129-08f1a3ea"), "alpha");
        assert_eq!(resolve_update_feed(None, "0.20.1-ALPHA.2"), "alpha");
        assert_eq!(resolve_update_feed(Some("alpha"), "0.20.1"), "alpha");
        assert_eq!(resolve_update_feed(Some("preview"), "0.20.1-alpha-20261129-08f1a3ea"), "preview");
        assert_eq!(resolve_update_feed(Some("stable"), "0.20.1-alpha-20261129-08f1a3ea"), "stable");
        assert_eq!(resolve_update_feed(Some("nightly"), "0.20.1-alpha-20261129-08f1a3ea"), "alpha");
    }

    #[test]
    fn document_emits_listening_locked_only_when_host_is_locked() {
        let root = std::env::temp_dir();
        let unlocked = document(None, 9899, &root, None, json!({}), false).unwrap();
        assert!(unlocked.get("listeningLocked").is_none());

        let locked = document(None, 9899, &root, None, json!({}), true).unwrap();
        assert_eq!(locked["listeningLocked"], json!(true));
    }

    #[tokio::test]
    async fn declared_capabilities_match_contract_and_mounted_routes() {
        let dir = dunce::canonicalize(crate::shared::test_dir("meta-capabilities")).unwrap();
        let stub_cli = write_stub_cli(&dir);
        let config_path = dir.join("config.yaml");
        std::fs::write(
            &config_path,
            format!("server:\n  opencodeBinary: {}\n", serde_json::to_string(&stub_cli).unwrap()),
        )
        .unwrap();
        let doc = document(Some(Uuid::new_v4()), 9899, &dir, None, json!({}), false).unwrap();
        let caps: Vec<&str> = doc["capabilities"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();

        // No duplicates, every capability belongs to `CODENOMAD_CAPABILITIES`.
        let unique: HashSet<&str> = caps.iter().copied().collect();
        assert_eq!(unique.len(), caps.len(), "duplicate capabilities: {caps:?}");
        for cap in &caps {
            assert!(CONTRACT_CAPABILITIES.contains(cap), "undeclared contract capability: {cap}");
        }

        // Required ported route families are declared; unported/refused families stay undeclared.
        for required in [
            "workspace-clone",
            "force-worktree-delete",
            "background-shells",
            "previews",
            "integrations",
            "history-search",
            "opencode-admin",
            "speech",
            "session-goals",
        ] {
            assert!(unique.contains(required), "missing capability {required} in {caps:?}");
        }

        // Build the real route tree mounted in `main.rs` with a sentinel 418 fallback so any
        // unmounted route returns 418 while mounted route families execute their real handlers.
        let auth = crate::auth::Auth::new(crate::auth::Settings {
            username: "opencode".into(),
            password: None,
            file: None,
            cookie: "cn".into(),
            token: false,
            skip: true,
            managed_local: false,
            idle: std::time::Duration::from_secs(60),
            absolute: std::time::Duration::from_secs(60),
        })
        .unwrap();
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        let settings =
            crate::settings::Settings::new(crate::settings::document::Location::resolve(config_path.to_str().unwrap()));
        let app = std::sync::Arc::new(crate::App::new(
            auth,
            0,
            dir.clone(),
            dir.clone(),
            false,
            settings,
            doc.clone(),
            crate::opencode::Native::connect(&stub_cli).unwrap(),
            std::path::PathBuf::from(&stub_cli),
            None,
            crate::files::watch::Watches::new(tx),
        ));
        app.native.pin_binary();
        assert_eq!(crate::opencode::update::selected_binary(&app).await.0, stub_cli);
        let shutdown = tokio_util::sync::CancellationToken::new();
        let router = Router::new()
            .merge(routes())
            .merge(crate::workspaces::routes())
            .merge(crate::files::routes())
            .merge(crate::git::routes())
            .merge(crate::worktrees::routes())
            .merge(crate::settings::routes())
            .merge(crate::opencode_settings::routes())
            .merge(crate::plugin_controls::routes())
            .merge(crate::integrations::routes())
            .merge(crate::sessions::routes(shutdown))
            .merge(crate::events::routes())
            .merge(crate::previews::routes())
            .merge(crate::native_browser::routes())
            .merge(crate::sidecars::routes())
            .merge(crate::speech::routes())
            .merge(crate::usage::routes())
            .merge(crate::provider_usage::routes())
            .merge(crate::opencode::routes())
            .merge(crate::opencode::install::routes())
            .merge(crate::auth::routes())
            .merge(crate::auth::local_routes())
            .merge(crate::auth::remote_routes())
            .fallback(|| async { axum::http::StatusCode::IM_A_TEAPOT })
            .layer(axum::Extension(crate::auth::Principal(tokio_util::sync::CancellationToken::new())))
            .layer(axum::Extension(Some(crate::auth::Principal(tokio_util::sync::CancellationToken::new()))))
            .with_state(app);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let base = format!("http://{addr}");
        let hold =
            client.delete(format!("{base}/api/native-browser/holds/{}", uuid::Uuid::new_v4())).send().await.unwrap();
        assert_eq!(hold.status(), reqwest::StatusCode::FORBIDDEN);

        // Each declared capability must map to a mounted route (status != 418).
        let probes: &[(&str, reqwest::Method, &str)] = &[
            ("workspaces", reqwest::Method::GET, "/api/workspaces"),
            ("events", reqwest::Method::POST, "/api/events"),
            ("workspace-files", reqwest::Method::GET, "/api/workspaces/missing/files"),
            ("workspace-git", reqwest::Method::GET, "/api/workspaces/missing/git-branches"),
            ("linked-worktrees", reqwest::Method::GET, "/api/workspaces/missing/worktrees"),
            ("force-worktree-delete", reqwest::Method::DELETE, "/api/workspaces/missing/worktrees/wt-1?force=true"),
            ("workspace-clone", reqwest::Method::POST, "/api/workspaces/clone"),
            ("history-search", reqwest::Method::POST, "/api/workspaces/missing/session-history/query"),
            ("history-prefetch", reqwest::Method::POST, "/api/workspaces/missing/session-history/window"),
            ("session-goals", reqwest::Method::GET, "/api/workspaces/missing/sessions/ses_1/goal"),
            ("background-shells", reqwest::Method::GET, "/api/workspaces/missing/background-shells?directory=/x"),
            ("config-files", reqwest::Method::GET, "/api/config-files"),
            ("previews", reqwest::Method::POST, "/api/previews"),
            ("sidecars", reqwest::Method::GET, "/api/sidecars"),
            ("service-usage", reqwest::Method::GET, "/api/workspaces/missing/service-usage"),
            ("provider-usage", reqwest::Method::GET, "/api/usage/openai"),
            ("plugin-controls", reqwest::Method::GET, "/api/workspaces/missing/plugin-controls"),
            ("integrations", reqwest::Method::GET, "/api/workspaces/missing/integrations"),
            ("websearch-settings", reqwest::Method::GET, "/api/workspaces/missing/websearch-settings"),
            ("image-settings", reqwest::Method::GET, "/api/workspaces/missing/image-settings"),
            ("remote-control", reqwest::Method::GET, "/api/remote-control/devices"),
            ("device-tabs", reqwest::Method::GET, "/api/storage/state/ui"),
            ("device-tab-windows", reqwest::Method::GET, "/api/storage/state/ui"),
            ("saved-profile-open", reqwest::Method::POST, "/api/remote-servers/missing/connect"),
            ("opencode-admin", reqwest::Method::POST, "/api/opencode/service"),
            ("settings-atomic-patches", reqwest::Method::GET, "/api/storage/config/ui"),
            (
                "conversation-permissions",
                reqwest::Method::GET,
                "/api/workspaces/missing/sessions/ses_1/permission-mode",
            ),
            ("speech", reqwest::Method::GET, "/api/speech/capabilities"),
        ];
        let probed: HashSet<&str> = probes.iter().map(|(cap, _, _)| *cap).collect();
        for cap in &unique {
            if *cap != "missions" {
                assert!(probed.contains(cap), "declared capability {cap} has no route probe");
            }
        }
        for (capability, method, path) in probes {
            assert!(unique.contains(capability), "probe capability {capability} not declared");
            let resp = client.request(method.clone(), format!("{base}{path}")).send().await.unwrap();
            assert_ne!(
                resp.status(),
                reqwest::StatusCode::IM_A_TEAPOT,
                "declared capability {capability} has unmounted route {method} {path}"
            );
        }
        assert!(dir.join("stub-invoked.txt").exists(), "opencode-admin probe must hit the isolated stub CLI");
        // Confirm `POST /api/opencode/update` is also mounted (invalid media type -> 415 without touching npm).
        let update_probe = client
            .post(format!("{base}/api/opencode/update"))
            .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
            .body("{}")
            .send()
            .await
            .unwrap();
        assert_eq!(update_probe.status(), reqwest::StatusCode::UNSUPPORTED_MEDIA_TYPE);

        // Confirm remote-servers routes deny missing Origin (403) and succeed locally with default config (200).
        let remote_probe_denied =
            client.post(format!("{base}/api/remote-servers/probe")).json(&json!({})).send().await.unwrap();
        assert_eq!(remote_probe_denied.status(), reqwest::StatusCode::FORBIDDEN);
        let remote_probe_ok = client
            .post(format!("{base}/api/remote-servers/probe"))
            .header(reqwest::header::ORIGIN, &base)
            .json(&json!({ "baseUrl": base, "skipTlsVerify": false }))
            .send()
            .await
            .unwrap();
        assert_eq!(remote_probe_ok.status(), reqwest::StatusCode::OK);
        let probe_json: Value = remote_probe_ok.json().await.unwrap();
        assert_eq!(probe_json["ok"], json!(true));
        assert_eq!(probe_json["reachable"], json!(true));

        let ssh_probe = client
            .get(format!("{base}/api/remote-servers/ssh-hosts"))
            .header(reqwest::header::ORIGIN, &base)
            .send()
            .await
            .unwrap();
        assert_eq!(ssh_probe.status(), reqwest::StatusCode::OK);
        let forget_ok = client
            .post(format!("{base}/api/remote-servers/srv_missing/forget"))
            .header(reqwest::header::ORIGIN, &base)
            .json(&json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(forget_ok.status(), reqwest::StatusCode::OK);

        // Confirm local remoteServers state patch works on default config (matching meta.serversManageable == true).
        let save_ok = client
            .patch(format!("{base}/api/storage/state/ui"))
            .json(&json!({
                "remoteServers": [{
                    "id": "srv_local_test",
                    "name": "Local Test",
                    "baseUrl": base,
                    "skipTlsVerify": false,
                    "createdAt": "2026-11-29T00:00:00.000Z",
                    "updatedAt": "2026-11-29T00:00:00.000Z"
                }]
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(save_ok.status(), reqwest::StatusCode::OK);

        // Confirm the mounted speech and goal handlers run.
        let live_speech = client.get(format!("{base}/api/speech/conversation/live")).send().await.unwrap();
        assert_eq!(live_speech.status(), reqwest::StatusCode::NOT_FOUND);
        let goals = client.get(format!("{base}/api/workspaces/missing/sessions/ses_1/goal")).send().await.unwrap();
        assert_eq!(goals.status(), reqwest::StatusCode::FORBIDDEN);
        assert_eq!(goals.headers()["cache-control"], "no-store");
        let force_delete =
            client.delete(format!("{base}/api/workspaces/missing/worktrees/wt-1?force=true")).send().await.unwrap();
        assert_eq!(force_delete.status(), reqwest::StatusCode::NOT_FOUND);

        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn remote_tls_channel_denies_remote_server_management_and_advertises_false() {
        let dir = std::env::temp_dir().join(format!("codenomad-rs-meta-tls-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.yaml"), "ui:\n  settings:\n    multiBackend: true\n").unwrap();
        let doc = document(Some(Uuid::new_v4()), 9899, &dir, None, json!({}), false).unwrap();
        let auth = crate::auth::Auth::new(crate::auth::Settings {
            username: "opencode".into(),
            password: None,
            file: None,
            cookie: "cn".into(),
            token: false,
            skip: true,
            managed_local: false,
            idle: std::time::Duration::from_secs(60),
            absolute: std::time::Duration::from_secs(60),
        })
        .unwrap();
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
            dir.join("config.yaml").to_str().unwrap(),
        ));
        let app = std::sync::Arc::new(crate::App::new(
            auth,
            0,
            dir.clone(),
            dir.clone(),
            false,
            settings,
            doc,
            crate::opencode::Native::connect("opencode").unwrap(),
            std::path::PathBuf::new(),
            None,
            crate::files::watch::Watches::new(tx),
        ));
        let channel = tls::Channel {
            origin: "https://remote.example".into(),
            origins: std::sync::Arc::from([]),
            ingress: false,
            socket: tokio_util::sync::CancellationToken::new(),
            principal: std::sync::Arc::new(std::sync::Mutex::new(None)),
        };
        let router = Router::new()
            .merge(routes())
            .merge(crate::settings::routes())
            .merge(crate::previews::routes())
            .layer(axum::Extension(channel))
            .layer(axum::Extension(crate::auth::Principal(tokio_util::sync::CancellationToken::new())))
            .with_state(app);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let base = format!("http://{addr}");

        let meta_doc: Value = client.get(format!("{base}/api/meta")).send().await.unwrap().json().await.unwrap();
        let remote_caps: Vec<&str> =
            meta_doc["capabilities"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert!(remote_caps.contains(&"workspace-clone"), "remote /api/meta must advertise workspace-clone");
        assert!(remote_caps.contains(&"previews"), "remote /api/meta must advertise previews");
        assert_eq!(meta_doc["localRequest"], json!(false));
        assert_eq!(meta_doc["sidecarsAllowed"], json!(false));
        assert_eq!(meta_doc["previewsUnavailable"], json!(true));
        assert_eq!(meta_doc["serversUsable"], json!(false));
        assert_eq!(meta_doc["serversManageable"], json!(false));
        assert_eq!(meta_doc["secretEntryAllowed"], json!(false));

        let probe_resp = client
            .post(format!("{base}/api/remote-servers/probe"))
            .header(reqwest::header::ORIGIN, "https://remote.example")
            .json(&json!({ "baseUrl": "http://127.0.0.1:9899" }))
            .send()
            .await
            .unwrap();
        assert_eq!(probe_resp.status(), reqwest::StatusCode::FORBIDDEN);

        let ssh_resp = client
            .get(format!("{base}/api/remote-servers/ssh-hosts"))
            .header(reqwest::header::ORIGIN, "https://remote.example")
            .send()
            .await
            .unwrap();
        assert_eq!(ssh_resp.status(), reqwest::StatusCode::FORBIDDEN);

        let save_tls_denied = client
            .patch(format!("{base}/api/storage/state/ui"))
            .json(&json!({ "remoteServers": [] }))
            .send()
            .await
            .unwrap();
        assert_eq!(save_tls_denied.status(), reqwest::StatusCode::NOT_IMPLEMENTED);

        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn local_meta_advertises_servers_capabilities_for_local_ui() {
        let root = std::env::temp_dir();
        let doc = document(Some(Uuid::new_v4()), 9899, &root, None, json!({}), false).unwrap();
        let caps: Vec<&str> = doc["capabilities"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert!(caps.contains(&"workspace-clone"));
        assert!(caps.contains(&"previews"));
        assert!(doc.get("previewsUnavailable").is_none());
        assert_eq!(doc["localRequest"], json!(true));
        assert_eq!(doc["serversUsable"], json!(true));
        assert_eq!(doc["serversManageable"], json!(true));
        assert_eq!(doc["secretEntryAllowed"], json!(true));
    }

    #[tokio::test]
    async fn remote_tls_meta_clears_previews_unavailable_when_devices_allow_previews() {
        let dir = std::env::temp_dir().join(format!("codenomad-rs-meta-previews-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let origin = "https://remote.example".to_owned();
        let devices = crate::auth::devices::open_for_test(&dir, origin.clone(), vec![origin.clone()]);
        let doc = document(Some(Uuid::new_v4()), 9899, &dir, None, json!({}), false).unwrap();
        let auth = crate::auth::Auth::new(crate::auth::Settings {
            username: "opencode".into(),
            password: None,
            file: None,
            cookie: "cn".into(),
            token: false,
            skip: true,
            managed_local: false,
            idle: std::time::Duration::from_secs(60),
            absolute: std::time::Duration::from_secs(60),
        })
        .unwrap();
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
            dir.join("config.yaml").to_str().unwrap(),
        ));
        let app = std::sync::Arc::new(crate::App::new(
            auth,
            0,
            dir.clone(),
            dir.clone(),
            false,
            settings,
            doc,
            crate::opencode::Native::connect("opencode").unwrap(),
            std::path::PathBuf::new(),
            Some(devices),
            crate::files::watch::Watches::new(tx),
        ));
        let channel = tls::Channel {
            origin,
            origins: std::sync::Arc::from([]),
            ingress: false,
            socket: tokio_util::sync::CancellationToken::new(),
            principal: std::sync::Arc::new(std::sync::Mutex::new(None)),
        };
        let router = Router::new()
            .merge(routes())
            .layer(axum::Extension(channel))
            .layer(axum::Extension(crate::auth::Principal(tokio_util::sync::CancellationToken::new())))
            .with_state(app);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        let meta_doc: Value = client.get(format!("http://{addr}/api/meta")).send().await.unwrap().json().await.unwrap();
        let caps: Vec<&str> = meta_doc["capabilities"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert!(caps.contains(&"workspace-clone"));
        assert!(caps.contains(&"previews"));
        assert_eq!(meta_doc["localRequest"], json!(false));
        assert!(
            meta_doc.get("previewsUnavailable").is_none(),
            "remote TLS /api/meta must omit previewsUnavailable when devices allow remote previews: {meta_doc}"
        );

        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn attach_remote_port_policy_records_lock_and_fallback_only_when_applicable() {
        let mut no_tls = json!({});
        attach_remote_port_policy(&mut no_tls, false, true, Some(8443));
        assert!(no_tls.get("remotePortLocked").is_none());
        assert!(no_tls.get("remotePortFallbackFrom").is_none());

        let mut matched = json!({ "remotePort": 8443 });
        attach_remote_port_policy(&mut matched, true, false, Some(8443));
        assert!(matched.get("remotePortLocked").is_none());
        assert!(matched.get("remotePortFallbackFrom").is_none());

        let mut fallback = json!({ "remotePort": 54321 });
        attach_remote_port_policy(&mut fallback, true, false, Some(8443));
        assert!(fallback.get("remotePortLocked").is_none());
        assert_eq!(fallback["remotePortFallbackFrom"], json!(8443));

        let mut locked = json!({ "remotePort": 9443 });
        attach_remote_port_policy(&mut locked, true, true, None);
        assert_eq!(locked["remotePortLocked"], json!(true));
        assert!(locked.get("remotePortFallbackFrom").is_none());
    }
}
