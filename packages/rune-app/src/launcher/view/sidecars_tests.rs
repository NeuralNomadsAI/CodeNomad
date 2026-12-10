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
        assert!(rt.find("launcher-new-sidecar").is_none());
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
        assert!(rt.find("launcher-new-sidecar").is_some());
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
        // followed by any open untimestamped workspace tab (alpha).
        let collected = recent::collect_recent_entries(&rt.state);
        let keys: Vec<&str> = collected.iter().take(4).map(|e| e.path.as_str()).collect();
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

        // Search filter matches SideCars by name and hides non-matching folders.
        rt.update(|s, _| {
            s.screen.launcher_mut().unwrap().recent_query = rune::TextEdit::new("docs");
        });
        rt.frame(0.02);
        assert!(rt.find("recent-sidecar-docs").is_some());
        assert!(rt.find("recent-sidecar-proxy").is_none());
        assert!(
            rt.find(&recent::recent_row_key("/Users/alice/work/newer"))
                .is_none()
        );
        rt.update(|s, _| {
            s.screen.launcher_mut().unwrap().recent_query = rune::TextEdit::new("");
        });
        rt.frame(0.02);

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
