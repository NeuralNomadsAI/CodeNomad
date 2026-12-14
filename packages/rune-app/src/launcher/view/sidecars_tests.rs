use super::tests::connected_home_state;
use crate::{launcher, launcher::recent, settings, workspace};
use codenomad_client::sidecars::{PrefixMode, SideCar, SideCarStatus};
use rune::{Env, Runtime};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

fn fixture_sidecar(id: &str, name: &str, status: SideCarStatus) -> SideCar {
    SideCar {
        id: id.into(),
        name: name.into(),
        port: 4100,
        insecure: false,
        prefix_mode: PrefixMode::Strip,
        status,
        created_at: "2026-01-01T00:00:00Z".into(),
        updated_at: "2026-01-01T00:00:00Z".into(),
    }
}

fn find_a11y<'a>(node: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
    if node.get("key").and_then(|v| v.as_str()) == Some(key) {
        return Some(node);
    }
    node.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| find_a11y(child, key))
}

fn start_sidecar_mock_server() -> (
    crate::backend::Backend,
    Arc<Mutex<Vec<serde_json::Value>>>,
    Arc<AtomicBool>,
    std::net::SocketAddr,
    std::thread::JoinHandle<()>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let patches = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
    let state_doc = Arc::new(Mutex::new(serde_json::json!({
        "recentFolders": [
            { "path": "/Users/alice/work/newer", "lastAccessed": 9_000_000_000_000u64 },
            { "path": "/Users/alice/work/older", "lastAccessed": 1_000u64 }
        ],
        "sidecarRecents": {
            "proxy": 2_000u64
        }
    })));
    let stop_flag = stop.clone();
    let recorded_patches = patches.clone();
    let server = std::thread::spawn(move || {
        let meta = r#"{"serverId":"srv-sidecars-test","apiContract":1,"serverVersion":"2.0.0-dev","localRequest":true,"serversUsable":true,"serversManageable":true,"secretEntryAllowed":true,"capabilities":["sidecars","saved-profile-open","temporary-workspaces","workspace-clone"],"ui":{"version":"2.0.0-dev","source":"bundled"}}"#;
        while !stop_flag.load(Ordering::SeqCst) {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            if stop_flag.load(Ordering::SeqCst) {
                break;
            }
            let mut buf = [0u8; 8192];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let first_line = req.lines().next().unwrap_or("");
            let mut parts = first_line.split_whitespace();
            let method = parts.next().unwrap_or("");
            let path = parts.next().unwrap_or("");
            if path.starts_with("/api/events") {
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\n\r\n: ok\n\n",
                );
                let _ = stream.flush();
                continue;
            }
            let body = if path.starts_with("/api/meta") {
                meta.to_owned()
            } else if path.starts_with("/api/sidecars") {
                r#"{"sidecars":[{"id":"docs","name":"Docs","port":4100,"insecure":false,"prefixMode":"strip","status":"running","createdAt":"2026-01-01T00:00:00Z","updatedAt":"2026-01-01T00:00:00Z"},{"id":"proxy","name":"Proxy","port":4101,"insecure":false,"prefixMode":"strip","status":"stopped","createdAt":"2026-01-01T00:00:00Z","updatedAt":"2026-01-01T00:00:00Z"}]}"#.to_owned()
            } else if method == "PATCH" && path.starts_with("/api/storage/state/ui") {
                let raw_body = req.split("\r\n\r\n").nth(1).unwrap_or("{}");
                let patch: serde_json::Value =
                    serde_json::from_str(raw_body).unwrap_or_else(|_| serde_json::json!({}));
                recorded_patches.lock().unwrap().push(patch.clone());
                let mut doc = state_doc.lock().unwrap();
                if let Some(changes) = patch.get("sidecarRecents").and_then(|v| v.as_object()) {
                    let map = doc["sidecarRecents"].as_object_mut().unwrap();
                    for (k, v) in changes {
                        if v.is_null() {
                            map.remove(k);
                        } else {
                            map.insert(k.clone(), v.clone());
                        }
                    }
                }
                doc.to_string()
            } else if path.starts_with("/api/storage/state/ui") {
                state_doc.lock().unwrap().to_string()
            } else {
                "{}".to_owned()
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    let backend = crate::backend::Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
    let attest = backend.clone();
    let (done_tx, done_rx) = crate::bounded(1);
    crate::platform::spawn(async move {
        let _ = done_tx.try_send(attest.attest_server().await.is_ok());
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        if let Ok(ok) = done_rx.try_recv() {
            assert!(ok, "attest_server failed against mock loopback");
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "attest_server timeout"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    (backend, patches, stop, addr, server)
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn home_detects_a_service_started_after_the_catalogue_was_loaded() {
    let (backend, _, stop, addr, server) = start_sidecar_mock_server();
    let mut s = connected_home_state();
    let l = s.screen.launcher_mut().unwrap();
    l.connection = Some(backend.clone());
    l.server_id = Some("srv-sidecars-test".into());
    settings::fixture_config(&mut s, &backend.base, serde_json::json!({"locale":"en"}));
    settings::fixture_backend(&mut s, backend);
    settings::seed_host_sidecars_for_test(
        &mut s,
        vec![fixture_sidecar("docs", "Docs", SideCarStatus::Stopped)],
    );
    let mut rt = Runtime::new(s, crate::view, (1120.0, 760.0), Env::new(false, 1.0));
    rt.update(|s, tx| workspace::open_sidecar_tab(s, "docs", tx));
    assert!(workspace::sidecar_tab_active(&rt.state));
    assert!(!crate::preview::is_active_sidecar(&rt.state));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut detected = false;
    while std::time::Instant::now() < deadline {
        rt.update(|s, tx| {
            settings::poll(s, tx);
        });
        detected = settings::sidecars_snapshot(&rt.state)
            .iter()
            .any(|sc| sc.id == "docs" && sc.status.is_running());
        if detected {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    stop.store(true, Ordering::SeqCst);
    let _ = std::net::TcpStream::connect(addr);
    server.join().unwrap();
    assert!(detected);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn opened_sidecars_record_display_filter_focus_and_remove_in_recent_tabs() {
    let (backend, patches, stop, addr, server) = start_sidecar_mock_server();
    crate::strings::with_locale("en", || {
        let mut s = connected_home_state();
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend.clone());
            l.server_id = Some("srv-sidecars-test".into());
            l.version_meta = Some(launcher::VersionMeta {
                servers_usable: Some(true),
                servers_manageable: Some(true),
                secret_entry_allowed: Some(true),
                saved_profile_open: true,
                local_request: Some(true),
                ..Default::default()
            });
        }
        settings::fixture_config(
            &mut s,
            &format!("http://{addr}/"),
            serde_json::json!({ "locale": "en", "multiBackend": true }),
        );
        settings::fixture_backend(&mut s, backend.clone());
        settings::fixture_state(
            &mut s,
            serde_json::json!({
                "locale": "en",
                "recentFolders": [
                    { "path": "/Users/alice/work/newer", "lastAccessed": 9_000_000_000_000u64 },
                    { "path": "/Users/alice/work/older", "lastAccessed": 1_000u64 }
                ],
                "sidecarRecents": {
                    "proxy": 2_000u64
                }
            }),
        );
        settings::seed_sidecars_for_test(
            &mut s,
            vec![
                fixture_sidecar("docs", "Docs", SideCarStatus::Running),
                fixture_sidecar("proxy", "Proxy", SideCarStatus::Stopped),
            ],
        );

        let mut rt = Runtime::new(s, crate::view, (1120.0, 760.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.frame(0.02);

        rt.update(|s, tx| {
            workspace::open_sidecar_in_tab(
                s,
                fixture_sidecar("docs", "Docs", SideCarStatus::Running),
                None,
                tx,
            );
        });

        // Wait for PATCH /api/storage/state/ui recording sidecarRecents.docs and live SideCar list.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            rt.update(|s, tx| {
                launcher::poll(s, tx);
                settings::poll(s, tx);
            });
            if patches
                .lock()
                .unwrap()
                .iter()
                .any(|p| p["sidecarRecents"]["docs"].is_number())
                && settings::sidecars_snapshot(&rt.state).len() == 2
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            patches.lock().unwrap().iter().any(
                |p| p["sidecarRecents"]["docs"].is_number() && p.get("recentFolders").is_none()
            ),
            "opening a SideCar must patch ui.sidecarRecents without altering recentFolders"
        );

        // Open a new blank tab to inspect Recent tabs on Home.
        rt.update(|s, tx| {
            workspace::new_tab(s, tx);
            launcher::poll(s, tx);
            settings::poll(s, tx);
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while settings::sidecars_snapshot(&rt.state).len() < 2
            && std::time::Instant::now() < deadline
        {
            rt.update(|s, tx| {
                launcher::poll(s, tx);
                settings::poll(s, tx);
            });
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        rt.frame(0.02);
        rt.frame(0.02);

        // Chronological order: newer (9e12) -> docs (now) -> proxy (2000) -> older (1000)
        // The window's open Alpha tab is absent from the host's recent folders.
        let collected = recent::collect_recent_entries(&rt.state);
        let keys: Vec<&str> = collected.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(
            keys,
            vec![
                "/Users/alice/work/newer",
                "docs",
                "proxy",
                "/Users/alice/work/older",
            ]
        );
        let docs_tab =
            workspace::open_tab_for_host_sidecar(&rt.state, "docs").expect("docs host sidecar tab");
        assert_eq!(collected[1].display_name, "Docs");
        assert_eq!(collected[1].display_path, "SideCar");
        assert_eq!(
            collected[1].open_tab_key.as_deref(),
            Some(docs_tab.as_str())
        );

        // Verify UI elements: Docs row, SideCar subtitle, OPEN badge, Proxy disabled.
        assert!(rt.find("recent-sidecar-docs").is_some());
        assert!(rt.find("recent-sidecar-open-docs").is_some());
        assert!(rt.find("recent-sidecar-proxy").is_some());
        let docs_sub = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("recent-sidecar-docs-path"))
            .expect("docs subtitle");
        assert_eq!(docs_sub.text.as_deref(), Some("SideCar"));
        let a11y = rt.accessibility_json();
        let proxy_row = find_a11y(&a11y, "recent-sidecar-proxy").expect("proxy recent row");
        assert!(
            proxy_row["states"]
                .as_array()
                .is_some_and(|states| states.iter().any(|s| s.as_str() == Some("disabled"))),
            "stopped SideCar in Recent tabs must be disabled: {proxy_row}"
        );

        // Search filter is pinned in the card toolbar above the scroll viewport, matches SideCars
        // by name, and clears on Escape without disconnecting a saved remote server.
        let toolbar_key = format!(
            "{}-toolbar",
            rune_theme_codenomad::launcher::RECENT_CARD_KEY
        );
        let scroll_key = format!("{}-scroll", rune_theme_codenomad::launcher::RECENT_CARD_KEY);
        let toolbar_rect = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some(toolbar_key.as_str()))
            .expect("recent card pinned toolbar")
            .rect;
        let scroll_rect = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some(scroll_key.as_str()))
            .expect("recent card scroll viewport")
            .rect;
        assert!(
            toolbar_rect[1] + toolbar_rect[3] <= scroll_rect[1] + 0.5,
            "recent-filter toolbar must sit pinned above the scrollable list: toolbar={toolbar_rect:?} scroll={scroll_rect:?}"
        );
        rt.update(|s, tx| {
            s.screen.launcher_mut().unwrap().recent_query = rune::TextEdit::new("docs");
            tx.focus("recent-filter", true);
        });
        rt.frame(0.02);
        assert!(rt.find("recent-sidecar-docs").is_some());
        assert!(rt.find("recent-sidecar-proxy").is_none());
        assert!(
            rt.find(&recent::recent_row_key("/Users/alice/work/newer"))
                .is_none()
        );
        rt.key(rune::KeyEvent {
            key: rune::Key::Escape,
            mods: rune::Mods::default(),
        });
        rt.frame(0.02);
        assert!(
            rt.state
                .screen
                .launcher()
                .unwrap()
                .recent_query
                .text
                .is_empty(),
            "Escape inside non-empty recent-filter must clear the query"
        );

        // Clicking an already-open recent SideCar focuses its tab instead of duplicating it.
        let tabs_before = rt.state.workspace.as_ref().unwrap().tab_count();
        let (rx, ry) = rt.find("recent-sidecar-docs").unwrap();
        rt.pointer_down(rx, ry);
        rt.pointer_up(rx, ry);
        rt.frame(0.02);
        assert_eq!(
            rt.state.workspace.as_ref().unwrap().tab_count(),
            tabs_before
        );
        assert_eq!(
            workspace::active_sidecar_tab_key(&rt.state).as_deref(),
            Some(docs_tab.as_str())
        );

        // Closing the Docs tab removes its OPEN badge; clicking recent-sidecar-docs reopens it.
        rt.update(|s, tx| workspace::close(s, &docs_tab, tx));
        rt.frame(0.02);
        assert!(rt.find("recent-sidecar-docs").is_some());
        assert!(rt.find("recent-sidecar-open-docs").is_none());
        let (rx, ry) = rt.find("recent-sidecar-docs").unwrap();
        let mut updated = settings::sidecars_snapshot(&rt.state);
        updated.iter_mut().find(|sc| sc.id == "docs").unwrap().port = 4500;
        settings::seed_sidecars_for_test(&mut rt.state, updated);
        rt.pointer_down(rx, ry);
        rt.pointer_up(rx, ry);
        rt.frame(0.02);
        assert!(workspace::active_sidecar_tab_key(&rt.state).is_some());
        let active = rt.state.preview.active_sidecar.as_ref().unwrap();
        assert_eq!(active.sidecar.port, 4500);

        // Open a blank tab and remove Proxy from Recent tabs via its overflow menu (no Rename item).
        rt.update(workspace::new_tab);
        rt.frame(0.02);
        let (mx, my) = rt
            .find("recent-sidecar-actions-proxy:trigger")
            .expect("proxy recent menu trigger");
        rt.pointer_down(mx, my);
        rt.pointer_up(mx, my);
        rt.frame(0.02);
        let menu_a11y = rt.accessibility_json().to_string();
        assert!(
            menu_a11y.contains("Remove from recent") && !menu_a11y.contains("Rename workspace"),
            "SideCar recent menu must offer only Remove from recent: {menu_a11y}"
        );
        rt.update(|s, tx| launcher::remove_sidecar_recent(s, "proxy", tx));
        rt.frame(0.02);
        assert!(rt.find("recent-sidecar-proxy").is_none());
        // Removing from recent must NOT delete the SideCar configuration.
        assert!(
            settings::sidecars_snapshot(&rt.state)
                .iter()
                .any(|sc| sc.id == "proxy")
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            rt.update(|s, tx| {
                launcher::poll(s, tx);
            });
            if rt
                .state
                .screen
                .launcher()
                .unwrap()
                .sidecar_recent_save_job
                .is_none()
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            patches.lock().unwrap().iter().any(|p| p["sidecarRecents"]
                .get("proxy")
                .is_some_and(serde_json::Value::is_null)),
            "removing a recent SideCar must patch sidecarRecents.proxy = null"
        );

        // A different device can remove an entry even while this window has its tab open.
        rt.update(|s, _| {
            settings::fixture_state(s, serde_json::json!({"sidecarRecents": {}}));
        });
        assert!(workspace::open_tab_for_host_sidecar(&rt.state, "docs").is_some());
        assert!(
            recent::collect_recent_entries(&rt.state)
                .iter()
                .all(|e| matches!(e.kind, recent::RecentKind::Folder))
        );
        rt.update(|s, _| {
            settings::fixture_state(s, serde_json::json!({"sidecarRecents": {"docs": 3000}}));
        });
        assert!(
            recent::collect_recent_entries(&rt.state)
                .iter()
                .any(|e| e.path == "docs" && e.open_tab_key.is_some())
        );

        // Browsing a saved remote server must never leak local recent SideCars.
        rt.update(|s, _| {
            let profile = codenomad_client::settings::servers::RemoteServerProfile {
                id: "srv-remote".into(),
                name: "Remote".into(),
                base_url: "https://remote.local:9899".into(),
                skip_tls_verify: false,
                tls_pin: None,
                ssh: None,
                extra: Default::default(),
            };
            s.screen.launcher_mut().unwrap().saved_server =
                Some(launcher::saved_server::Selection::fixture_connected(
                    profile,
                    backend.clone(),
                    "srv-remote".into(),
                ));
        });
        assert!(
            recent::collect_recent_entries(&rt.state)
                .iter()
                .all(|e| matches!(e.kind, recent::RecentKind::Folder)),
            "local recent SideCars must not leak when browsing a saved remote server"
        );
    });

    stop.store(true, Ordering::SeqCst);
    let _ = std::net::TcpStream::connect(addr);
    let _ = server.join();
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct CrudMockServer {
    pub(crate) backend: crate::backend::Backend,
    pub(crate) store: Arc<Mutex<Vec<serde_json::Value>>>,
    pub(crate) requests: Arc<Mutex<Vec<(String, String, serde_json::Value)>>>,
    hold_post: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    addr: std::net::SocketAddr,
    thread: Option<std::thread::JoinHandle<()>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for CrudMockServer {
    fn drop(&mut self) {
        self.hold_post.store(false, Ordering::SeqCst);
        self.stop.store(true, Ordering::SeqCst);
        let _ = std::net::TcpStream::connect(self.addr);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl CrudMockServer {
    pub(crate) fn start(initial_sidecars: Vec<serde_json::Value>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let hold_post = Arc::new(AtomicBool::new(false));
        let requests = Arc::new(Mutex::new(Vec::<(String, String, serde_json::Value)>::new()));
        let store = Arc::new(Mutex::new(initial_sidecars));

        let stop_flag = stop.clone();
        let hold_flag = hold_post.clone();
        let req_log = requests.clone();
        let store_ref = store.clone();
        let thread = std::thread::spawn(move || {
            let meta = r#"{"serverId":"srv-crud","apiContract":1,"serverVersion":"2.0.0-dev","localRequest":true,"serversUsable":true,"serversManageable":true,"secretEntryAllowed":true,"capabilities":["sidecars","saved-profile-open"],"ui":{"version":"2.0.0-dev","source":"bundled"}}"#;
            let remote_meta = r#"{"serverId":"srv-remote-crud","apiContract":1,"serverVersion":"2.0.0-dev","capabilities":["sidecars"]}"#;
            let authority = "b".repeat(43);
            while !stop_flag.load(Ordering::SeqCst) {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                if stop_flag.load(Ordering::SeqCst) {
                    break;
                }
                let mut buf = [0u8; 8192];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let mut parts = first_line.split_whitespace();
                let method = parts.next().unwrap_or("").to_owned();
                let path = parts.next().unwrap_or("").to_owned();
                let raw_body = req.split("\r\n\r\n").nth(1).unwrap_or("");
                let json_body: serde_json::Value =
                    serde_json::from_str(raw_body).unwrap_or_else(|_| serde_json::json!({}));

                if path.starts_with("/api/events") || path.contains("/api/events") {
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\n\r\n: ok\n\n",
                    );
                    let _ = stream.flush();
                    let stop_sse = stop_flag.clone();
                    std::thread::spawn(move || {
                        while !stop_sse.load(Ordering::SeqCst) {
                            std::thread::sleep(std::time::Duration::from_millis(10));
                        }
                        drop(stream);
                    });
                    continue;
                }

                // Strip relay prefix `/api/backends/<id>` if present so both local and remote share CRUD logic.
                let (is_relayed, effective_path) =
                    if let Some(rest) = path.strip_prefix("/api/backends/") {
                        let inner = rest.find('/').map_or("", |i| &rest[i..]);
                        (true, inner.to_owned())
                    } else {
                        (false, path.clone())
                    };

                if effective_path.starts_with("/api/sidecars") {
                    if method == "POST" {
                        while hold_flag.load(Ordering::SeqCst) && !stop_flag.load(Ordering::SeqCst)
                        {
                            std::thread::sleep(std::time::Duration::from_millis(10));
                        }
                    }
                    req_log
                        .lock()
                        .unwrap()
                        .push((method.clone(), path.clone(), json_body.clone()));
                }

                let mut extra_headers = String::new();
                let (status, body) = if path.starts_with("/api/backends/")
                    && effective_path.starts_with("/api/meta")
                {
                    extra_headers = format!("X-CodeNomad-Backend-Authority: {authority}\r\n");
                    ("200 OK", remote_meta.to_owned())
                } else if effective_path.starts_with("/api/meta") {
                    ("200 OK", meta.to_owned())
                } else if effective_path.starts_with("/api/filesystem") {
                    (
                        "200 OK",
                        r#"{"absolute":"/srv","entries":[{"name":"repo-a","path":"/srv/repo-a","type":"directory"}]}"#
                            .to_owned(),
                    )
                } else if effective_path == "/api/sidecars" && method == "GET" {
                    let items = store_ref.lock().unwrap().clone();
                    (
                        "200 OK",
                        serde_json::json!({ "sidecars": items }).to_string(),
                    )
                } else if effective_path == "/api/sidecars" && method == "POST" {
                    let name = json_body["name"].as_str().unwrap_or("app").to_owned();
                    let id = codenomad_client::sidecars::derive_id(&name)
                        .unwrap_or_else(|| "sidecar".into());
                    let created = serde_json::json!({
                        "id": id,
                        "kind": "port",
                        "name": name,
                        "port": json_body["port"].as_u64().unwrap_or(3000),
                        "insecure": json_body["insecure"].as_bool().unwrap_or(false),
                        "prefixMode": json_body["prefixMode"].as_str().unwrap_or("strip"),
                        "status": "running",
                        "createdAt": "2026-01-01T00:00:00Z",
                        "updatedAt": "2026-01-01T00:00:00Z"
                    });
                    let mut items = store_ref.lock().unwrap();
                    items.retain(|item| item["id"] != created["id"]);
                    items.push(created.clone());
                    ("201 Created", created.to_string())
                } else if let Some(id) = effective_path.strip_prefix("/api/sidecars/")
                    && method == "PUT"
                {
                    let mut items = store_ref.lock().unwrap();
                    if let Some(existing) = items.iter_mut().find(|item| item["id"] == id) {
                        existing["name"] = json_body["name"].clone();
                        existing["port"] = json_body["port"].clone();
                        existing["insecure"] = json_body["insecure"].clone();
                        existing["prefixMode"] = json_body["prefixMode"].clone();
                        ("200 OK", existing.to_string())
                    } else {
                        ("404 Not Found", r#"{"error":"Not found"}"#.to_owned())
                    }
                } else if let Some(id) = effective_path.strip_prefix("/api/sidecars/")
                    && method == "DELETE"
                {
                    let mut items = store_ref.lock().unwrap();
                    items.retain(|item| item["id"] != id);
                    ("204 No Content", String::new())
                } else if is_relayed && effective_path.starts_with("/api/storage/state/ui") {
                    ("200 OK", r#"{"sidecarRecents":{"docs":4001}}"#.to_owned())
                } else if is_relayed && effective_path.starts_with("/api/workspaces") {
                    ("200 OK", "[]".to_owned())
                } else {
                    ("200 OK", "{}".to_owned())
                };
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{extra_headers}Connection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        let backend = crate::backend::Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
        let attest = backend.clone();
        let (done_tx, done_rx) = crate::bounded(1);
        crate::platform::spawn(async move {
            let _ = done_tx.try_send(attest.attest_server().await.is_ok());
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if let Ok(ok) = done_rx.try_recv() {
                assert!(ok, "attest_server failed against mock loopback");
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "attest_server timeout"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        Self {
            backend,
            store,
            requests,
            hold_post,
            stop,
            addr,
            thread: Some(thread),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn returning_home_cancels_remote_recent_rename() {
    let mut s = connected_home_state();
    settings::fixture_state(
        &mut s,
        serde_json::json!({"recentFolders":[{"path":"/repo"}]}),
    );
    let mut tx = rune::Tx::default();
    let remote = launcher::saved_server::Selection::fixture_connected(
        serde_json::from_value(serde_json::json!({
            "id":"studio", "name":"Studio", "baseUrl":"https://studio.test"
        }))
        .unwrap(),
        crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap(),
        "remote".into(),
    );
    assert!(launcher::saved_server::activate(
        s.screen.launcher_mut().unwrap(),
        Some(remote)
    ));
    assert!(crate::shell::tab_rename::open_for_folder(
        &mut s, "/repo", "Studio", None, &mut tx
    ));
    launcher::saved_server::back(&mut s, &mut tx);
    crate::shell::tab_rename::commit(&mut s, &mut tx);
    assert!(s.screen.launcher().unwrap().custom_names.is_empty());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn remote_open_sidecar_badge_matches_across_blank_tabs_with_fresh_client_id() {
    use codenomad_client::settings::servers::{RemoteServerProfile, admit_profile};

    let server = CrudMockServer::start(vec![serde_json::json!({
        "id": "docs",
        "kind": "port",
        "name": "Remote Docs",
        "port": 4000,
        "insecure": false,
        "prefixMode": "strip",
        "status": "running",
        "createdAt": "2026-01-01T00:00:00Z",
        "updatedAt": "2026-01-01T00:00:00Z"
    })]);
    let profile = RemoteServerProfile {
        id: "srv-remote".into(),
        name: "Studio".into(),
        base_url: format!("http://{}/", server.addr),
        skip_tls_verify: false,
        tls_pin: None,
        ssh: None,
        extra: Default::default(),
    };
    let relayed_tab1 = crate::platform::block_on(admit_profile(&server.backend, &profile))
        .expect("admit first relayed connection");
    let relayed_tab2 = crate::platform::block_on(admit_profile(&server.backend, &profile))
        .expect("admit second relayed connection");
    assert_ne!(
        relayed_tab1.client_id, relayed_tab2.client_id,
        "each saved-server connection gets a fresh client_id"
    );

    crate::strings::with_locale("en", || {
        let mut s = connected_home_state();
        settings::fixture_state(&mut s, serde_json::json!({"remoteServers": [profile]}));
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(server.backend.clone());
            l.server_id = Some("srv-host".into());
            l.version_meta = Some(launcher::VersionMeta::fixture_local_servers());
        }
        let mut rt = Runtime::new(s, crate::view, (1120.0, 760.0), Env::new(false, 1.0));
        rt.frame(0.0);

        // Open Remote Docs in tab 1 using relayed_tab1.
        let remote_docs = fixture_sidecar("docs", "Remote Docs", SideCarStatus::Running);
        rt.update(|s, tx| {
            workspace::open_remote_sidecar_in_tab(s, remote_docs.clone(), relayed_tab1.clone(), tx);
        });
        rt.frame(0.02);
        let sidecar_tab_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
        let tab_count_after_open = rt.state.workspace.as_ref().unwrap().tab_count();

        // Closing Settings releases its observer but the tab still belongs to this relay.
        let (watch, task) = codenomad_client::settings::PreferencesWatch::task(
            relayed_tab1.clone(),
            None,
            Arc::new(|| {}),
        );
        crate::platform::spawn(task);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !watch.is_connected() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let stopped = watch.stop();
        while !stopped.is_closed() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }

        // Open a new blank tab and connect to the same saved server via relayed_tab2 (different client_id).
        rt.update(|s, tx| {
            workspace::new_tab(s, tx);
            let l = s.screen.launcher_mut().unwrap();
            launcher::saved_server::activate(
                l,
                Some(launcher::saved_server::Selection::fixture_connected(
                    profile.clone(),
                    relayed_tab2.clone(),
                    "srv-remote-id".into(),
                )),
            );
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            rt.update(|s, tx| {
                launcher::poll(s, tx);
            });
            rt.frame(0.02);
            if rt.find("recent-sidecar-open-docs").is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        assert!(
            rt.find("recent-sidecar-open-docs").is_some(),
            "OPEN badge must match across blank tabs with different client_id for the same server"
        );

        // Clicking the SideCar row focuses the existing tab instead of opening a duplicate.
        server.store.lock().unwrap()[0]["port"] = 4500.into();
        let (rx, ry) = rt.find("recent-sidecar-docs").unwrap();
        rt.pointer_down(rx, ry);
        rt.pointer_up(rx, ry);
        rt.frame(0.02);
        assert_eq!(
            rt.state.workspace.as_ref().unwrap().active_key(),
            sidecar_tab_key
        );
        assert_eq!(
            rt.state.workspace.as_ref().unwrap().tab_count(),
            tab_count_after_open + 1,
            "clicking an already-open remote SideCar must focus its existing tab without creating a duplicate"
        );
        let bounds = [0.0, 40.0, 1120.0, 720.0];
        rt.update(|s, tx| crate::preview::measure_viewport(s, bounds, tx));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while rt
            .state
            .preview
            .active_sidecar
            .as_ref()
            .unwrap()
            .sidecar
            .port
            != 4500
        {
            assert!(std::time::Instant::now() < deadline, "stale remote port");
            rt.update(|s, tx| {
                crate::preview::poll(s, tx);
            });
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(rt.state.preview.viewport_bounds, Some(bounds));
        rt.update(workspace::new_tab);
        server.store.lock().unwrap().clear();
        rt.update(|s, tx| workspace::select(s, &sidecar_tab_key, tx));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while workspace::open_tab_for_remote_sidecar(&rt.state, &relayed_tab1, "docs").is_some() {
            assert!(
                std::time::Instant::now() < deadline,
                "deleted SideCar still open"
            );
            rt.update(|s, tx| {
                crate::preview::poll(s, tx);
            });
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(rt.state.preview.active_sidecar.is_none());
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn sidecar_recent_save_job_fences_stale_host_replies_and_clears_on_primary_host_change() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().unwrap();
    let release = Arc::new(AtomicBool::new(false));
    let release_srv = release.clone();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            while !release_srv.load(Ordering::SeqCst) {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let body = serde_json::json!({
                "sidecarRecents": { "stale-host-a": 999_999 }
            })
            .to_string();
            let _ = stream.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            );
        }
    });

    crate::strings::with_locale("en", || {
        let host_a = crate::backend::Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
        let host_b = crate::backend::Backend::unauthenticated("http://127.0.0.1:1/").unwrap();
        let mut s = connected_home_state();
        settings::fixture_state(&mut s, serde_json::json!({ "sidecarRecents": {} }));
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(host_a.clone());
        }
        let mut rt = Runtime::new(s, crate::view, (1120.0, 760.0), Env::new(false, 1.0));
        rt.frame(0.0);

        // Start a SideCar recent PATCH against Host A while response is held.
        rt.update(|s, tx| {
            launcher::remember_sidecar_recent(s, "stale-host-a", 999_999);
            assert!(crate::shell::tab_rename::open_for_folder(
                s, "/repo", "Host A", None, tx
            ));
        });
        // Switch primary host to Host B (clears local_sidecar_recents & drops Host A's job).
        rt.update(|s, tx| {
            settings::fixture_state(s, serde_json::json!({ "sidecarRecents": {} }));
            launcher::apply_connected_for_test(s, host_b.clone(), "srv-host-b".into(), tx);
            assert!(!crate::shell::tab_rename::is_open(s));
        });
        release.store(true, Ordering::SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(40));
        rt.update(|s, tx| {
            launcher::poll(s, tx);
        });
        assert!(
            settings::sidecar_recents(&rt.state).is_empty(),
            "stale sidecarRecents reply from previous host must never pollute new primary host"
        );
        assert!(
            rt.state
                .screen
                .launcher()
                .unwrap()
                .local_sidecar_recents
                .is_empty(),
            "switching primary host must clear optimistic local_sidecar_recents"
        );
    });
}
