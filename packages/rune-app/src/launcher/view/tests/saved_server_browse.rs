use super::*;
use crate::shell;

#[test]
fn rendered_saved_server_rejects_a_changed_destination() {
    let mut s = connected_home_state();
    s.screen.launcher_mut().unwrap().version_meta =
        Some(launcher::VersionMeta::fixture_local_servers());
    let servers = |url: &str| {
        serde_json::json!({
            "remoteServers": [{"id":"studio", "name":"Studio", "baseUrl":url}]
        })
    };
    settings::fixture_state(&mut s, servers("https://studio.test"));
    let mut rt = Runtime::new(s, crate::view, (1040.0, 720.0), Env::new(false, 1.0));
    rt.frame(0.0);
    rt.frame(0.02);
    let (x, y) = rt.find("launcher-saved-server-studio").unwrap();
    settings::fixture_state(&mut rt.state, servers("https://studio.test:9443"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert!(rt.state.screen.launcher().unwrap().saved_server.is_none());
}

#[test]
fn saved_server_browse_stays_on_home_while_connecting_then_renders_inline_browser() {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::{Duration, Instant},
    };

    let home_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let home_addr = home_listener.local_addr().unwrap();
    let home_stop = Arc::new(AtomicBool::new(false));
    let home_stop_bg = home_stop.clone();
    let home_server = std::thread::spawn(move || {
        while !home_stop_bg.load(Ordering::SeqCst) {
            if let Ok((stream, _)) = home_listener.accept() {
                if home_stop_bg.load(Ordering::SeqCst) {
                    break;
                }
                std::thread::spawn(move || {
                    let _hold = stream;
                    std::thread::sleep(Duration::from_secs(5));
                });
            }
        }
    });

    let fs_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let fs_addr = fs_listener.local_addr().unwrap();
    let fs_release = Arc::new(AtomicBool::new(false));
    let fs_release_bg = fs_release.clone();
    let fs_stop = Arc::new(AtomicBool::new(false));
    let fs_stop_bg = fs_stop.clone();
    let fs_server = std::thread::spawn(move || {
        while !fs_stop_bg.load(Ordering::SeqCst) {
            let Ok((mut stream, _)) = fs_listener.accept() else {
                break;
            };
            if fs_stop_bg.load(Ordering::SeqCst) {
                break;
            }
            let release = fs_release_bg.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]);
                let target = head
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or_default()
                    .to_owned();
                if target.starts_with("/api/filesystem") {
                    while !release.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    let (status, body) = if target == "/api/filesystem?includeFiles=" {
                        (
                            "200 OK",
                            serde_json::json!({
                                "entries": [
                                    {"name": "alpha", "path": "/srv/alpha", "type": "directory"},
                                    {"name": "beta", "path": "/srv/beta", "type": "directory"}
                                ],
                                "metadata": {
                                    "scope": "unrestricted",
                                    "currentPath": "/srv",
                                    "rootPath": "/srv",
                                    "homePath": "/home/me",
                                    "displayPath": "/srv",
                                    "pathKind": "absolute",
                                    "parentPath": "/"
                                }
                            }),
                        )
                    } else if target == "/api/filesystem?includeFiles=&path=%2Fsrv%2Falpha" {
                        (
                            "200 OK",
                            serde_json::json!({
                                "entries": [],
                                "metadata": {
                                    "scope": "unrestricted",
                                    "currentPath": "/srv/alpha",
                                    "rootPath": "/srv",
                                    "homePath": "/home/me",
                                    "displayPath": "/srv/alpha",
                                    "pathKind": "absolute",
                                    "parentPath": "/srv"
                                }
                            }),
                        )
                    } else {
                        ("404 Not Found", serde_json::json!({"error": "ENOENT"}))
                    };
                    let body = body.to_string();
                    let _ = stream.write_all(
                        format!(
                            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    );
                } else {
                    std::thread::sleep(Duration::from_secs(5));
                }
            });
        }
    });

    crate::strings::with_locale("en", || {
        let mut s = connected_home_state();
        {
            let l = s.screen.launcher_mut().unwrap();
            l.connection = Some(
                crate::backend::Backend::unauthenticated(&format!("http://{home_addr}/")).unwrap(),
            );
            l.version_meta = Some(launcher::VersionMeta::fixture_local_servers());
        }
        settings::fixture_config(
            &mut s,
            &format!("http://{home_addr}/"),
            serde_json::json!({ "locale": "en", "multiBackend": true }),
        );
        settings::fixture_state(
            &mut s,
            serde_json::json!({
                "locale": "en",
                "remoteServers": [
                    {
                        "id": "srv-studio",
                        "name": "Studio",
                        "baseUrl": "https://studio.local:9899",
                        "skipTlsVerify": false
                    }
                ]
            }),
        );

        let mut rt = Runtime::new(s, crate::view, (1120.0, 760.0), Env::new(false, 1.0));
        rt.on_key =
            Some(|s, event, tx| crate::strings::with_locale("en", || shell::keys(s, event, tx)));
        rt.frame(0.0);
        rt.frame(0.02);

        // Local Home shows This computer + trailing folder action + saved server.
        assert!(rt.find("browse").is_some());
        assert!(rt.find("browse-folders").is_some());
        assert!(rt.find("launcher-saved-server-srv-studio").is_some());

        // Clicking a saved server keeps the 2-column Home screen and permanent Sources list (never flashes Connect).
        let (sx, sy) = rt.find("launcher-saved-server-srv-studio").unwrap();
        rt.pointer_down(sx, sy);
        rt.pointer_up(sx, sy);
        rt.frame(0.02);
        rt.frame(0.02);

        assert!(
            rt.find("launcher-connect-card").is_none(),
            "auto-connecting a saved server must never flash the full-screen Connect card"
        );
        assert!(
            rt.find(theme::BROWSE_CARD_KEY).is_some() && rt.find(theme::RECENT_CARD_KEY).is_some(),
            "2-column Home Browse + Recent cards must stay visible while auto-connecting"
        );
        assert!(
            rt.find("browse").is_some()
                && rt.find("launcher-saved-server-srv-studio").is_some()
                && rt.find("browse-folders").is_some()
                && rt.find("saved-server-info").is_some()
                && rt.find("remote-server-loading").is_some(),
            "Sources and local browsing stay available while Recent tabs loads"
        );
        assert!(
            rt.find("saved-server-back").is_none()
                && rt.find("saved-server-request-device-access").is_none()
                && rt.find("connect").is_none()
                && rt.find("launcher-home-status").is_none(),
            "auto-connecting must keep permanent Sources list without Back to Browse or premature auth buttons"
        );
        assert!(
            rt.elements()
                .iter()
                .all(|el| el.key.as_deref() != Some("launcher-recent-card-count")),
            "Recent tabs header count must stay hidden while auto-connecting"
        );

        // Info trigger in Recent tabs header reveals name — baseUrl on demand.
        let (ix, iy) = rt.find("saved-server-info").unwrap();
        rt.pointer_down(ix, iy);
        rt.pointer_up(ix, iy);
        rt.frame(0.02);
        assert!(
            rt.accessibility_json()
                .to_string()
                .contains("Studio — https://studio.local:9899"),
            "info trigger must expose server name and baseUrl on demand"
        );

        // Once connected, the selected server row exposes its trailing folder button and empty Recent tabs offers Browse folders.
        let remote_backend =
            crate::backend::Backend::unauthenticated(&format!("http://{fs_addr}/")).unwrap();
        rt.update(|s, tx| {
            let l = s.screen.launcher_mut().unwrap();
            l.pending = false;
            l.saved_server_connecting = false;
            launcher::apply_connected_for_test(s, remote_backend.clone(), "srv-remote".into(), tx);
        });
        rt.frame(0.02);
        assert!(
            rt.find("launcher-saved-server-srv-studio-browse").is_some()
                && rt.find("recent-empty-browse").is_some(),
            "connected saved server must show trailing folder button on server row and Browse button in empty Recent tabs"
        );

        // Clicking the trailing folder button opens DirectoryBrowserDialog targeting the saved server.
        fs_release.store(true, Ordering::SeqCst);
        let (fx, fy) = rt.find("launcher-saved-server-srv-studio-browse").unwrap();
        rt.pointer_down(fx, fy);
        rt.pointer_up(fx, fy);
        let until = Instant::now() + Duration::from_secs(30);
        while rt.find("directory-browser-row-0").is_none() {
            assert!(
                Instant::now() < until,
                "DirectoryBrowserDialog never listed remote server folders"
            );
            rt.update(|s, tx| {
                let _ = shell::poll(s, tx);
            });
            rt.frame(0.02);
            std::thread::sleep(Duration::from_millis(5));
        }

        rt.frame(1.0);
        assert!(rt.find("directory-browser").is_some());
        let (_, source_y) = rt.find("launcher-saved-server-srv-studio-row").unwrap();
        rt.pointer_down(8.0, source_y);
        rt.pointer_up(8.0, source_y);
        rt.frame(0.02);
        assert!(!shell::directory_browser::is_open(&rt.state));
        rt.update(|s, tx| {
            shell::poll(s, tx);
        });
        rt.frame(1.0);
        let (fx, fy) = rt.find("launcher-saved-server-srv-studio-browse").unwrap();
        rt.pointer_down(fx, fy);
        rt.pointer_up(fx, fy);
        rt.frame(0.02);
        assert!(
            shell::directory_browser::is_open(&rt.state),
            "folder trigger did not reopen the popup"
        );
        let until = Instant::now() + Duration::from_secs(30);
        while rt.find("directory-browser-row-0").is_none() {
            assert!(Instant::now() < until, "popup did not reopen");
            rt.update(|s, tx| {
                let _ = shell::poll(s, tx);
            });
            rt.frame(0.02);
            std::thread::sleep(Duration::from_millis(5));
        }
        // Navigate into /srv/alpha and open it on the saved server.
        let (ax, ay) = rt.find("directory-browser-row-0").unwrap();
        rt.pointer_down(ax, ay);
        rt.pointer_up(ax, ay);
        let until = Instant::now() + Duration::from_secs(30);
        while rt.find("directory-browser-row-0").is_some()
            || !rt.accessibility_json().to_string().contains("/srv/alpha")
        {
            assert!(Instant::now() < until, "did not navigate into /srv/alpha");
            rt.update(|s, tx| {
                let _ = shell::poll(s, tx);
            });
            rt.frame(0.02);
            std::thread::sleep(Duration::from_millis(5));
        }
        let (ox, oy) = rt.find("directory-browser-open").unwrap();
        rt.pointer_down(ox, oy);
        rt.pointer_up(ox, oy);
        rt.frame(0.02);
        assert!(
            !shell::directory_browser::is_open(&rt.state),
            "confirming Open in DirectoryBrowserDialog must close the dialog"
        );
        assert_eq!(
            rt.state.screen.launcher().unwrap().folder.text,
            "/srv/alpha",
            "DirectoryBrowserDialog Open must start opening the chosen remote folder"
        );

        // Clear pending open and verify 1-click switch back to This computer via the permanent Sources row.
        rt.update(|s, _| {
            let l = s.screen.launcher_mut().unwrap();
            l.clear_pending_for_test();
        });
        rt.frame(0.02);
        let (bx, by) = rt.find("browse").unwrap();
        rt.pointer_down(bx, by);
        rt.pointer_up(bx, by);
        rt.frame(0.02);
        assert!(
            rt.state.screen.launcher().unwrap().saved_server.is_none(),
            "clicking This computer must 1-click switch back from a saved server to local"
        );
        assert!(rt.find("launcher-saved-server-srv-studio").is_some());
    });

    home_stop.store(true, Ordering::SeqCst);
    let _ = std::net::TcpStream::connect(home_addr);
    let _ = home_server.join();
    fs_stop.store(true, Ordering::SeqCst);
    fs_release.store(true, Ordering::SeqCst);
    let _ = std::net::TcpStream::connect(fs_addr);
    let _ = fs_server.join();
}

#[test]
fn saved_server_ctrl_o_and_windows_drives_work_in_directory_browser_and_tab_switch_preserves_sources()
 {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        time::{Duration, Instant},
    };

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for mut socket in listener.incoming().flatten() {
            let mut req = [0u8; 4096];
            let n = socket.read(&mut req).unwrap_or(0);
            let head = String::from_utf8_lossy(&req[..n]);
            let target = head.split_whitespace().nth(1).unwrap_or_default();
            let (status, body) = if target == "/api/filesystem?includeFiles=" {
                (
                    "200 OK",
                    serde_json::json!({
                        "entries": [{"name": "C:\\", "path": "C:\\", "type": "directory"}],
                        "metadata": {
                            "scope": "unrestricted",
                            "currentPath": "__drives__",
                            "rootPath": "__drives__",
                            "displayPath": "Drives",
                            "pathKind": "drives"
                        }
                    }),
                )
            } else {
                (
                    "200 OK",
                    serde_json::json!({
                        "entries": [{"name": "repo", "path": "C:\\repo", "type": "directory"}],
                        "metadata": {
                            "scope": "unrestricted",
                            "currentPath": "C:\\",
                            "rootPath": "C:\\",
                            "displayPath": "C:\\",
                            "pathKind": "absolute",
                            "parentPath": "__drives__"
                        }
                    }),
                )
            };
            let body = body.to_string();
            let _ = socket.write_all(
                format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            );
        }
    });

    crate::strings::with_locale("en", || {
        let mut s = connected_home_state();
        {
            let l = s.screen.launcher_mut().unwrap();
            l.version_meta = Some(launcher::VersionMeta::fixture_local_servers());
        }
        settings::fixture_config(
            &mut s,
            "http://127.0.0.1:1/",
            serde_json::json!({
                "locale": "en",
                "multiBackend": true,
                "hotkeys": { "browse-folder": [{ "key": "o", "mod": true }] }
            }),
        );
        settings::fixture_state(
            &mut s,
            serde_json::json!({
                "locale": "en",
                "remoteServers": [{
                    "id": "srv-win",
                    "name": "WinBox",
                    "baseUrl": "https://winbox.local:9899",
                    "skipTlsVerify": false
                }]
            }),
        );
        let backend = crate::backend::Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
        let profile = codenomad_client::settings::servers::RemoteServerProfile {
            id: "srv-win".into(),
            name: "WinBox".into(),
            base_url: "https://winbox.local:9899".into(),
            skip_tls_verify: false,
            tls_pin: None,
            ssh: None,
            extra: Default::default(),
        };
        let mut rt = Runtime::new(s, crate::view, (1120.0, 760.0), Env::new(false, 1.0));
        rt.on_key =
            Some(|s, event, tx| crate::strings::with_locale("en", || shell::keys(s, event, tx)));
        rt.frame(0.0);
        let remote_tab = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
        rt.update(|s, tx| {
            let l = s.screen.launcher_mut().unwrap();
            launcher::saved_server::activate(
                l,
                Some(launcher::saved_server::Selection::fixture_connected(
                    profile.clone(),
                    backend.clone(),
                    "srv-remote".into(),
                )),
            );
            launcher::apply_connected_for_test(s, backend.clone(), "srv-remote".into(), tx);
        });
        rt.frame(0.02);

        // Ctrl+O on a connected saved server opens DirectoryBrowserDialog.
        settings::fixture_shortcuts(
            &rt.state,
            serde_json::json!({"browse-folder": [{"key": "o", "mod": true}]}),
        );
        let mods = rune::Mods {
            ctrl: !cfg!(target_os = "macos"),
            cmd: true,
            logo: cfg!(target_os = "macos"),
            shift: false,
            alt: false,
        };
        rt.key(rune::KeyEvent {
            key: rune::Key::Command('o'),
            mods,
        });
        let until = Instant::now() + Duration::from_secs(30);
        while rt.find("directory-browser-row-0").is_none() {
            assert!(
                Instant::now() < until,
                "Ctrl+O did not open DirectoryBrowserDialog and list __drives__"
            );
            rt.update(|s, tx| {
                let _ = shell::poll(s, tx);
            });
            rt.frame(0.02);
            std::thread::sleep(Duration::from_millis(5));
        }

        // At Windows __drives__, Open and New Folder must stay disabled until a drive is entered.
        let open_btn = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("directory-browser-open"))
            .expect("open button");
        let new_folder_btn = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("directory-browser-new-folder"))
            .expect("new folder button");
        assert!(
            !open_btn.focusable && !new_folder_btn.focusable,
            "Open and New Folder must stay disabled on Windows __drives__"
        );

        // Enter C:\ -> Open becomes enabled once C:\ finishes loading.
        let (dx, dy) = rt.find("directory-browser-row-0").unwrap();
        rt.pointer_down(dx, dy);
        rt.pointer_up(dx, dy);
        let until = Instant::now() + Duration::from_secs(30);
        while rt.find("directory-browser-row-up").is_none()
            || !rt.accessibility_json().to_string().contains("repo")
        {
            assert!(Instant::now() < until, "did not navigate into C:\\");
            rt.update(|s, tx| {
                let _ = shell::poll(s, tx);
            });
            rt.frame(0.02);
            std::thread::sleep(Duration::from_millis(5));
        }
        let open_btn = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("directory-browser-open"))
            .expect("open button");
        assert!(open_btn.focusable, "Open must enable inside C:\\");

        // Close dialog, switch to tab-0, then back to the connected saved-server tab.
        let (cx, cy) = rt.find("directory-browser-cancel").unwrap();
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        rt.frame(0.02);
        rt.update(|s, tx| {
            workspace::select(s, "tab-0", tx);
        });
        rt.frame(0.02);
        rt.update(|s, tx| {
            workspace::select(s, &remote_tab, tx);
        });
        rt.frame(0.02);
        assert!(
            rt.find("browse").is_some()
                && rt.find("launcher-saved-server-srv-win").is_some()
                && rt.find("launcher-saved-server-srv-win-browse").is_some()
                && rt.find("recent-empty-browse").is_some(),
            "returning to a connected saved-server tab must keep permanent Sources list and folder actions ready"
        );
    });
}
