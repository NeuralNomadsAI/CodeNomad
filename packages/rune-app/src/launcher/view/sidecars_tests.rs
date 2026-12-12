use super::tests::connected_home_state;
use crate::{launcher, launcher::recent, settings, workspace};
use codenomad_client::sidecars::{PrefixMode, SideCar, SideCarStatus};
use rune::{Env, Key, KeyEvent, Mods, Runtime};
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
fn browse_sidecars_catalog_navigation_open_badge_empty_state_escape_and_resets() {
    let (backend, _patches, stop, addr, server) = start_sidecar_mock_server();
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
                "remoteServers": [{
                    "id": "srv-studio",
                    "name": "Studio",
                    "baseUrl": "https://studio.local:9899",
                    "skipTlsVerify": false
                }],
                "recentFolders": [{ "path": "/Users/alice/work/alpha", "lastAccessed": 5000 }]
            }),
        );
        settings::seed_sidecars_for_test(&mut s, Vec::new());

        let mut rt = Runtime::new(s, crate::view, (1120.0, 760.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.frame(0.02);

        // Browse root shows single SideCars entry + saved server + This computer = 3 items.
        assert!(rt.find("launcher-browse-sidecars").is_some());
        assert!(rt.find("sidecars-catalog-add").is_none());
        let root_count = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("launcher-browse-card-count"))
            .expect("browse count");
        assert_eq!(root_count.text.as_deref(), Some("3 items"));

        // Clicking SideCars opens catalog sub-view with empty state, Back, +, 0 items,
        // hides server-add footer, and keeps top actions and Recent tabs intact.
        let (x, y) = rt.find("launcher-browse-sidecars").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        assert!(rt.state.screen.launcher().unwrap().browse_sidecars);
        assert!(rt.find("sidecars-back").is_some());
        assert!(rt.find("sidecars-catalog-add").is_some());
        assert!(rt.find(launcher::server_add::INPUT_KEY).is_none());
        assert!(rt.find("launcher-recent-card").is_some());
        assert!(rt.find(launcher::clone::CLONE_BUTTON_KEY).is_some());
        let sub_a11y = rt.accessibility_json().to_string();
        assert!(
            sub_a11y.contains("No SideCars configured."),
            "empty SideCars catalog must show localized empty state: {sub_a11y}"
        );
        let empty_count = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("launcher-browse-card-count"))
            .expect("sub-view count");
        assert_eq!(empty_count.text.as_deref(), Some("0 items"));

        // Seed 2 SideCars (1 running, 1 stopped) and open the running one in a tab.
        rt.update(|s, tx| {
            settings::seed_sidecars_for_test(
                s,
                vec![
                    fixture_sidecar("docs", "Docs", SideCarStatus::Running),
                    fixture_sidecar("proxy", "Proxy", SideCarStatus::Stopped),
                ],
            );
            assert!(workspace::open_sidecar_in_tab(
                s,
                fixture_sidecar("docs", "Docs", SideCarStatus::Running),
                None,
                tx,
            ));
            // Opening a SideCar switches tabs and resets browse_sidecars.
            assert!(!s.screen.launcher().unwrap().browse_sidecars);
            workspace::new_tab(s, tx);
        });
        rt.frame(0.02);

        // Enter SideCars sub-view again on the new blank tab.
        let (x, y) = rt.find("launcher-browse-sidecars").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);

        let sub_count = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("launcher-browse-card-count"))
            .expect("populated sub-view count");
        assert_eq!(sub_count.text.as_deref(), Some("2 items"));
        assert!(rt.find("launcher-sidecar-docs").is_some());
        assert!(rt.find("launcher-sidecar-open-docs").is_some());
        assert!(rt.find("launcher-sidecar-proxy").is_some());
        let a11y = rt.accessibility_json();
        let proxy_node = find_a11y(&a11y, "launcher-sidecar-proxy").expect("proxy a11y");
        assert!(
            proxy_node["states"]
                .as_array()
                .is_some_and(|states| states.iter().any(|s| s.as_str() == Some("disabled"))),
            "stopped SideCar must be disabled: {proxy_node}"
        );

        // Clicking OPEN badge focuses the existing Docs tab without creating a duplicate tab.
        let docs_tab =
            workspace::open_tab_for_host_sidecar(&rt.state, "docs").expect("docs host sidecar tab");
        let blank_tab = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
        let tabs_before = rt.state.workspace.as_ref().unwrap().tab_count();
        let (ox, oy) = rt.find("launcher-sidecar-open-docs").unwrap();
        rt.pointer_down(ox, oy);
        rt.pointer_up(ox, oy);
        rt.frame(0.02);
        assert_eq!(
            rt.state.workspace.as_ref().unwrap().tab_count(),
            tabs_before
        );
        assert_eq!(
            workspace::active_sidecar_tab_key(&rt.state).as_deref(),
            Some(docs_tab.as_str())
        );

        // Switch back to the blank tab, re-enter SideCars sub-view, and press Escape to return.
        rt.update(|s, tx| workspace::select(s, &blank_tab, tx));
        rt.frame(0.02);
        assert!(!rt.state.screen.launcher().unwrap().browse_sidecars);
        let (x, y) = rt.find("launcher-browse-sidecars").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        assert!(rt.state.screen.launcher().unwrap().browse_sidecars);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(0.02);
        assert!(
            !rt.state.screen.launcher().unwrap().browse_sidecars,
            "Escape must return from SideCars sub-view to Browse root"
        );
        assert!(rt.find("launcher-browse-sidecars").is_some());

        // Enter SideCars sub-view and verify Back button returns cleanly.
        let (x, y) = rt.find("launcher-browse-sidecars").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        let (bx, by) = rt.find("sidecars-back").unwrap();
        rt.pointer_down(bx, by);
        rt.pointer_up(bx, by);
        rt.frame(0.02);
        assert!(!rt.state.screen.launcher().unwrap().browse_sidecars);

        // Enter SideCars sub-view and verify saved_server::select resets it.
        let (x, y) = rt.find("launcher-browse-sidecars").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        let profile = settings::remote_servers_snapshot(&rt.state)
            .into_iter()
            .next()
            .unwrap();
        rt.update(|s, tx| {
            assert!(launcher::saved_server::select(s, profile, false, tx));
        });
        assert!(!rt.state.screen.launcher().unwrap().browse_sidecars);
    });

    stop.store(true, Ordering::SeqCst);
    let _ = std::net::TcpStream::connect(addr);
    let _ = server.join();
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

        // Open Docs from the SideCars catalog sub-view.
        let (x, y) = rt.find("launcher-browse-sidecars").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        let (dx, dy) = rt.find("launcher-sidecar-docs").unwrap();
        rt.pointer_down(dx, dy);
        rt.pointer_up(dx, dy);
        rt.frame(0.02);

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
        rt.pointer_down(rx, ry);
        rt.pointer_up(rx, ry);
        rt.frame(0.02);
        assert!(workspace::active_sidecar_tab_key(&rt.state).is_some());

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
            if patches
                .lock()
                .unwrap()
                .iter()
                .any(|p| p["sidecarRecents"]["proxy"].is_null())
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            patches
                .lock()
                .unwrap()
                .iter()
                .any(|p| p["sidecarRecents"]["proxy"].is_null()),
            "removing a recent SideCar must patch sidecarRecents.proxy = null"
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
                .all(recent::RecentEntry::is_folder),
            "local recent SideCars must not leak when browsing a saved remote server"
        );
    });

    stop.store(true, Ordering::SeqCst);
    let _ = std::net::TcpStream::connect(addr);
    let _ = server.join();
}

#[cfg(not(target_arch = "wasm32"))]
struct CrudMockServer {
    backend: crate::backend::Backend,
    requests: Arc<Mutex<Vec<(String, String, serde_json::Value)>>>,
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
    fn start(initial_sidecars: Vec<serde_json::Value>) -> Self {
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
fn local_sidecars_inline_form_validates_cancels_creates_edits_and_deletes() {
    let server = CrudMockServer::start(vec![]);
    crate::strings::with_locale("en", || {
        let mut s = connected_home_state();
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(server.backend.clone());
            l.server_id = Some("srv-crud".into());
            l.version_meta = Some(launcher::VersionMeta::fixture_local_servers());
        }
        settings::fixture_config(
            &mut s,
            &format!("http://{}/", server.addr),
            serde_json::json!({ "locale": "en", "multiBackend": true }),
        );
        settings::fixture_backend(&mut s, server.backend.clone());
        let mut rt = Runtime::new(s, crate::view, (1120.0, 760.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.frame(0.02);

        // Enter SideCars catalog and click + to open inline form (never leaving Home).
        let (x, y) = rt.find("launcher-browse-sidecars").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        let (ax, ay) = rt.find("sidecars-catalog-add").unwrap();
        rt.pointer_down(ax, ay);
        rt.pointer_up(ax, ay);
        rt.frame(0.02);
        assert!(rt.find("sidecars-inline-form").is_some());
        assert!(rt.find("sidecars-form-name").is_some());
        assert!(rt.find("sidecars-form-port").is_some());

        // Submitting invalid fields shows validation error without issuing any POST.
        let (sx, sy) = rt.find("sidecars-form-submit").unwrap();
        rt.pointer_down(sx, sy);
        rt.pointer_up(sx, sy);
        rt.frame(0.02);
        assert!(
            rt.state
                .screen
                .launcher()
                .unwrap()
                .sidecar_catalog
                .form
                .as_ref()
                .unwrap()
                .error
                .is_some()
        );
        assert!(
            server
                .requests
                .lock()
                .unwrap()
                .iter()
                .all(|(m, _, _)| m != "POST")
        );

        // Cancel closes inline form cleanly; + reopens it.
        let (cx, cy) = rt.find("sidecars-form-cancel").unwrap();
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        rt.frame(0.02);
        assert!(rt.find("sidecars-inline-form").is_none());
        let (ax, ay) = rt.find("sidecars-catalog-add").unwrap();
        rt.pointer_down(ax, ay);
        rt.pointer_up(ax, ay);
        rt.frame(0.02);

        // Fill valid Create form (HTTP + Preserve prefix) and submit -> POST /api/sidecars.
        rt.update(|s, _| {
            let form = s
                .screen
                .launcher_mut()
                .unwrap()
                .sidecar_catalog
                .form
                .as_mut()
                .unwrap();
            form.name = rune::TextEdit::new("Storybook");
            form.port = rune::TextEdit::new("6006");
            form.insecure = true;
            form.prefix_mode = PrefixMode::Preserve;
        });
        rt.frame(0.02);
        let (sx, sy) = rt.find("sidecars-form-submit").unwrap();
        rt.pointer_down(sx, sy);
        rt.pointer_up(sx, sy);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            rt.update(|s, tx| {
                launcher::poll(s, tx);
                settings::poll(s, tx);
            });
            rt.frame(0.02);
            if settings::sidecars_snapshot(&rt.state)
                .iter()
                .any(|sc| sc.id == "storybook")
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(rt.find("sidecars-inline-form").is_none());
        assert!(rt.find("launcher-sidecar-storybook").is_some());
        assert!(server.requests.lock().unwrap().iter().any(|(m, p, body)| {
            m == "POST"
                && p == "/api/sidecars"
                && body["name"] == "Storybook"
                && body["port"] == 6006
                && body["insecure"] == true
                && body["prefixMode"] == "preserve"
        }));

        // Edit the created SideCar -> PUT /api/sidecars/storybook.
        let (ex, ey) = rt.find("sidecar-edit-storybook").unwrap();
        rt.pointer_down(ex, ey);
        rt.pointer_up(ex, ey);
        rt.frame(0.02);
        {
            let form = rt
                .state
                .screen
                .launcher()
                .unwrap()
                .sidecar_catalog
                .form
                .as_ref()
                .expect("edit form open");
            assert_eq!(form.editing_id.as_deref(), Some("storybook"));
            assert_eq!(form.name.text, "Storybook");
            assert_eq!(form.port.text, "6006");
            assert!(form.insecure);
            assert_eq!(form.prefix_mode, PrefixMode::Preserve);
        }
        rt.update(|s, _| {
            let form = s
                .screen
                .launcher_mut()
                .unwrap()
                .sidecar_catalog
                .form
                .as_mut()
                .unwrap();
            form.name = rune::TextEdit::new("Storybook UI");
            form.port = rune::TextEdit::new("6007");
        });
        rt.frame(0.02);
        let (sx, sy) = rt.find("sidecars-form-submit").unwrap();
        rt.pointer_down(sx, sy);
        rt.pointer_up(sx, sy);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            rt.update(|s, tx| {
                launcher::poll(s, tx);
                settings::poll(s, tx);
            });
            rt.frame(0.02);
            if settings::sidecars_snapshot(&rt.state)
                .iter()
                .any(|sc| sc.id == "storybook" && sc.port == 6007 && sc.name == "Storybook UI")
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(server.requests.lock().unwrap().iter().any(|(m, p, body)| {
            m == "PUT"
                && p == "/api/sidecars/storybook"
                && body["name"] == "Storybook UI"
                && body["port"] == 6007
        }));

        // Delete the SideCar -> DELETE /api/sidecars/storybook.
        let (dx, dy) = rt.find("sidecar-delete-storybook").unwrap();
        rt.pointer_down(dx, dy);
        rt.pointer_up(dx, dy);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            rt.update(|s, tx| {
                launcher::poll(s, tx);
                settings::poll(s, tx);
            });
            rt.frame(0.02);
            if settings::sidecars_snapshot(&rt.state).is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(rt.find("launcher-sidecar-storybook").is_none());
        assert!(
            server
                .requests
                .lock()
                .unwrap()
                .iter()
                .any(|(m, p, _)| m == "DELETE" && p == "/api/sidecars/storybook")
        );
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn remote_browse_sidecars_catalog_crud_escape_stepping_and_stale_fencing() {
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
    let relayed = crate::platform::block_on(admit_profile(&server.backend, &profile))
        .expect("admit relayed remote profile");

    crate::strings::with_locale("en", || {
        let mut s = connected_home_state();
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(server.backend.clone());
            l.server_id = Some("srv-crud".into());
            l.version_meta = Some(launcher::VersionMeta::fixture_local_servers());
            launcher::saved_server::activate(
                l,
                Some(launcher::saved_server::Selection::fixture_connected(
                    profile.clone(),
                    relayed.clone(),
                    "srv-remote-crud".into(),
                )),
            );
        }
        let mut rt = Runtime::new(s, crate::view, (1120.0, 760.0), Env::new(false, 1.0));
        rt.frame(0.0);

        // Wait for remote folder listing + remote SideCars initial poll.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            rt.update(|s, tx| {
                launcher::poll(s, tx);
            });
            rt.frame(0.02);
            if !launcher::remote_sidecars::items(rt.state.screen.launcher().unwrap()).is_empty()
                && rt.find("launcher-browse-sidecars").is_some()
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        // Remote Browse shows SideCars catalog entry (NOT flat launcher-remote-sidecar-docs).
        assert!(rt.find("launcher-browse-sidecars").is_some());
        assert!(rt.find("launcher-remote-sidecar-docs").is_none());

        // Enter remote SideCars catalog -> shows Remote Docs.
        let (x, y) = rt.find("launcher-browse-sidecars").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        assert!(rt.state.screen.launcher().unwrap().browse_sidecars);
        assert!(rt.find("launcher-sidecar-docs").is_some());

        // Inline Create -> POST /api/backends/srv-remote/api/sidecars.
        let (ax, ay) = rt.find("sidecars-catalog-add").unwrap();
        rt.pointer_down(ax, ay);
        rt.pointer_up(ax, ay);
        rt.frame(0.02);
        rt.update(|s, _| {
            let form = s
                .screen
                .launcher_mut()
                .unwrap()
                .sidecar_catalog
                .form
                .as_mut()
                .unwrap();
            form.name = rune::TextEdit::new("Grafana");
            form.port = rune::TextEdit::new("3001");
            form.insecure = true;
        });
        rt.frame(0.02);
        let (sx, sy) = rt.find("sidecars-form-submit").unwrap();
        rt.pointer_down(sx, sy);
        rt.pointer_up(sx, sy);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            rt.update(|s, tx| {
                launcher::poll(s, tx);
            });
            rt.frame(0.02);
            if launcher::remote_sidecars::items(rt.state.screen.launcher().unwrap())
                .iter()
                .any(|sc| sc.id == "grafana")
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(server.requests.lock().unwrap().iter().any(|(m, p, body)| {
            m == "POST"
                && p == "/api/backends/srv-remote/api/sidecars"
                && body["name"] == "Grafana"
                && body["port"] == 3001
        }));

        // Inline Edit -> PUT /api/backends/srv-remote/api/sidecars/grafana.
        let (ex, ey) = rt.find("sidecar-edit-grafana").unwrap();
        rt.pointer_down(ex, ey);
        rt.pointer_up(ex, ey);
        rt.frame(0.02);
        rt.update(|s, _| {
            let form = s
                .screen
                .launcher_mut()
                .unwrap()
                .sidecar_catalog
                .form
                .as_mut()
                .unwrap();
            form.name = rune::TextEdit::new("Grafana Metrics");
            form.port = rune::TextEdit::new("3002");
        });
        rt.frame(0.02);
        let (sx, sy) = rt.find("sidecars-form-submit").unwrap();
        rt.pointer_down(sx, sy);
        rt.pointer_up(sx, sy);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            rt.update(|s, tx| {
                launcher::poll(s, tx);
            });
            rt.frame(0.02);
            if launcher::remote_sidecars::items(rt.state.screen.launcher().unwrap())
                .iter()
                .any(|sc| sc.id == "grafana" && sc.port == 3002)
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(server.requests.lock().unwrap().iter().any(|(m, p, body)| {
            m == "PUT"
                && p == "/api/backends/srv-remote/api/sidecars/grafana"
                && body["name"] == "Grafana Metrics"
                && body["port"] == 3002
        }));

        // Inline Delete -> DELETE /api/backends/srv-remote/api/sidecars/grafana.
        let (dx, dy) = rt.find("sidecar-delete-grafana").unwrap();
        rt.pointer_down(dx, dy);
        rt.pointer_up(dx, dy);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            rt.update(|s, tx| {
                launcher::poll(s, tx);
            });
            rt.frame(0.02);
            if launcher::remote_sidecars::items(rt.state.screen.launcher().unwrap())
                .iter()
                .all(|sc| sc.id != "grafana")
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(server.requests.lock().unwrap().iter().any(|(m, p, _)| {
            m == "DELETE" && p == "/api/backends/srv-remote/api/sidecars/grafana"
        }));

        // Stale-response fencing: hold a remote POST, switch back to local root, then release POST.
        let (ax, ay) = rt.find("sidecars-catalog-add").unwrap();
        rt.pointer_down(ax, ay);
        rt.pointer_up(ax, ay);
        rt.frame(0.02);
        rt.update(|s, _| {
            let form = s
                .screen
                .launcher_mut()
                .unwrap()
                .sidecar_catalog
                .form
                .as_mut()
                .unwrap();
            form.name = rune::TextEdit::new("Stale App");
            form.port = rune::TextEdit::new("7777");
        });
        server.hold_post.store(true, Ordering::SeqCst);
        rt.frame(0.02);
        let (sx, sy) = rt.find("sidecars-form-submit").unwrap();
        rt.pointer_down(sx, sy);
        rt.pointer_up(sx, sy);
        rt.frame(0.02);
        assert!(
            rt.state
                .screen
                .launcher()
                .unwrap()
                .sidecar_catalog
                .is_busy()
        );
        rt.update(launcher::saved_server::back);
        server.hold_post.store(false, Ordering::SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(50));
        rt.update(|s, tx| {
            launcher::poll(s, tx);
        });
        assert!(rt.state.screen.launcher().unwrap().saved_server.is_none());
        assert!(
            settings::sidecars_snapshot(&rt.state)
                .iter()
                .all(|sc| sc.id != "stale-app"),
            "stale remote create response must never pollute local SideCars"
        );

        // 3-step Escape stepping on remote server: inline form -> SideCars catalog -> Sources list (remote stays selected) -> local root.
        rt.update(|s, _| {
            let l = s.screen.launcher_mut().unwrap();
            launcher::saved_server::activate(
                l,
                Some(launcher::saved_server::Selection::fixture_connected(
                    profile.clone(),
                    relayed.clone(),
                    "srv-remote-crud".into(),
                )),
            );
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            rt.update(|s, tx| {
                launcher::poll(s, tx);
            });
            rt.frame(0.02);
            if rt.find("launcher-browse-sidecars").is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let (x, y) = rt.find("launcher-browse-sidecars").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        let (ax, ay) = rt.find("sidecars-catalog-add").unwrap();
        rt.pointer_down(ax, ay);
        rt.pointer_up(ax, ay);
        rt.frame(0.02);
        assert!(rt.find("sidecars-inline-form").is_some());

        // Escape #1 closes only the inline form, staying inside remote SideCars catalog.
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(0.02);
        assert!(rt.find("sidecars-inline-form").is_none());
        assert!(rt.state.screen.launcher().unwrap().browse_sidecars);
        assert!(rt.state.screen.launcher().unwrap().saved_server.is_some());

        // Escape #2 exits SideCars catalog back to Sources list while preserving the active remote server.
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(0.02);
        assert!(!rt.state.screen.launcher().unwrap().browse_sidecars);
        assert!(rt.state.screen.launcher().unwrap().saved_server.is_some());
        assert!(rt.find("browse").is_some());
        assert!(rt.find("launcher-browse-sidecars").is_some());

        // Escape #3 exits remote server back to local This computer.
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(0.02);
        assert!(rt.state.screen.launcher().unwrap().saved_server.is_none());
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn entering_local_sidecars_catalog_triggers_fresh_local_sidecars_load() {
    let server = CrudMockServer::start(vec![serde_json::json!({
        "id": "docs",
        "kind": "port",
        "name": "Local Docs",
        "port": 4000,
        "insecure": false,
        "prefixMode": "strip",
        "status": "running",
        "createdAt": "2026-01-01T00:00:00Z",
        "updatedAt": "2026-01-01T00:00:00Z"
    })]);

    crate::strings::with_locale("en", || {
        let mut s = connected_home_state();
        settings::fixture_config(
            &mut s,
            &format!("http://{}/", server.addr),
            serde_json::json!({ "locale": "en" }),
        );
        settings::fixture_backend(&mut s, server.backend.clone());
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(server.backend.clone());
        }
        let mut rt = Runtime::new(s, crate::view, (1120.0, 760.0), Env::new(false, 1.0));
        rt.frame(0.0);
        // Wait for initial load so entering SideCars catalog proves a forced second GET fires.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while settings::sidecars_snapshot(&rt.state).is_empty() {
            assert!(std::time::Instant::now() < deadline);
            rt.update(|s, tx| {
                launcher::poll(s, tx);
                settings::poll(s, tx);
            });
            rt.frame(0.02);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let gets_before = server
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, p, _)| m == "GET" && p == "/api/sidecars")
            .count();

        let (x, y) = rt.find("launcher-browse-sidecars").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while server
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, p, _)| m == "GET" && p == "/api/sidecars")
            .count()
            <= gets_before
        {
            assert!(
                std::time::Instant::now() < deadline,
                "entering local SideCars catalog must trigger a fresh GET /api/sidecars"
            );
            rt.update(|s, tx| {
                launcher::poll(s, tx);
                settings::poll(s, tx);
            });
            rt.frame(0.02);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    });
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
            if !launcher::remote_sidecars::items(rt.state.screen.launcher().unwrap()).is_empty()
                && rt.find("launcher-browse-sidecars").is_some()
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        let (x, y) = rt.find("launcher-browse-sidecars").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        assert!(
            rt.find("launcher-sidecar-open-docs").is_some(),
            "OPEN badge must match across blank tabs with different client_id for the same server"
        );

        // Clicking the SideCar row focuses the existing tab instead of opening a duplicate.
        let (rx, ry) = rt.find("launcher-sidecar-docs").unwrap();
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
        rt.update(|s, _| {
            launcher::remember_sidecar_recent(s, "stale-host-a", 999_999);
        });
        // Switch primary host to Host B (clears local_sidecar_recents & drops Host A's job).
        rt.update(|s, tx| {
            settings::fixture_state(s, serde_json::json!({ "sidecarRecents": {} }));
            launcher::apply_connected_for_test(s, host_b.clone(), "srv-host-b".into(), tx);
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

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn inline_sidecar_form_error_persists_after_enter_key_up_and_clears_on_edit() {
    let server = CrudMockServer::start(Vec::new());
    crate::strings::with_locale("en", || {
        let mut s = connected_home_state();
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(server.backend.clone());
        }
        settings::fixture_config(
            &mut s,
            &format!("http://{}/", server.addr),
            serde_json::json!({ "locale": "en" }),
        );
        settings::fixture_backend(&mut s, server.backend.clone());
        let mut rt = Runtime::new(s, crate::view, (1120.0, 760.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.frame(0.02);

        let (x, y) = rt.find("launcher-browse-sidecars").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);

        let (ax, ay) = rt.find("sidecars-catalog-add").unwrap();
        rt.pointer_down(ax, ay);
        rt.pointer_up(ax, ay);
        rt.frame(0.02);
        let (nx, ny) = rt.find("sidecars-form-name").unwrap();
        rt.pointer_down(nx, ny);
        rt.pointer_up(nx, ny);
        rt.frame(0.02);

        // Press and release Enter on the empty form: validation error must survive key_up(Enter).
        let enter = KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        };
        rt.key(enter.clone());
        rt.frame(0.02);
        rt.key_up(enter);
        rt.frame(0.02);
        assert!(
            rt.find("sidecars-form-error").is_some(),
            "Enter key release must not clear sidecars-form-error"
        );

        // Typing into the name field fires on_change and clears sidecars-form-error.
        let letter = KeyEvent {
            key: Key::Text("a".into()),
            mods: Mods::default(),
        };
        rt.key(letter.clone());
        rt.frame(0.02);
        rt.key_up(letter);
        rt.frame(0.02);
        assert!(
            rt.find("sidecars-form-error").is_none(),
            "editing text in the SideCar form must clear sidecars-form-error"
        );
    });
}
