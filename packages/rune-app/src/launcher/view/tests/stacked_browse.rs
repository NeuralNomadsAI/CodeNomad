use super::*;

#[test]
fn server_add_blocks_pairing_without_secret_entry_and_reconnect_rearms_meta() {
    crate::strings::with_locale("fr", || {
        let mut s = connected_home_state();
        settings::fixture_state(&mut s, serde_json::json!({ "locale": "fr" }));
        let backend = s.screen.launcher().unwrap().connection.clone().unwrap();
        if let Some(l) = s.screen.launcher_mut() {
            l.version_meta = Some(launcher::VersionMeta {
                server_version: Some("1.2.0-dev-a".into()),
                update_feed: Some("preview".into()),
                servers_usable: Some(true),
                servers_manageable: Some(true),
                secret_entry_allowed: Some(false),
                ..Default::default()
            });
        }
        let mut rt = Runtime::new(s, crate::view, (1120.0, 760.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.frame(0.02);

        // Pairing link is blocked and cleared when secretEntryAllowed is false.
        rt.update(|s, tx| {
            s.screen.launcher_mut().unwrap().server_add.input =
                rune::TextEdit::new("https://remote.example/remote-pair#super-secret-code");
            launcher::server_add::submit(s, tx);
        });
        rt.frame(0.02);
        let launcher_state = rt.state.screen.launcher().unwrap();
        assert!(
            launcher_state.server_add.input.text.is_empty(),
            "pairing link must be cleared immediately when secretEntryAllowed is false"
        );
        assert!(
            !launcher_state.server_add.is_busy_for_test(),
            "blocked pairing link must never start a network request"
        );
        let a11y = rt.accessibility_json().to_string();
        assert!(
            a11y.contains("Utilisez HTTPS ou le Contrôle à distance pour saisir des identifiants."),
            "secretEntryForbidden error must be announced: {a11y}"
        );
        assert!(
            rt.elements().iter().any(|el| el.role == "alert"),
            "error banner must expose alert role"
        );

        // Reconnecting / re-authenticating on the same connection re-arms meta_flight for the new generation.
        rt.update(|s, tx| {
            launcher::apply_connected_for_test(s, backend.clone(), "srv-local".into(), tx);
        });
        let l = rt.state.screen.launcher().unwrap();
        assert_eq!(
            launcher::meta::flight_generation(&rt.state),
            Some(l.connection_generation),
            "reconnect with existing version_meta must re-arm meta_flight with the current generation"
        );
    });
}

#[cfg(not(target_arch = "wasm32"))]
fn start_stacked_sidecar_probe_server() -> (
    crate::backend::Backend,
    std::sync::Arc<std::sync::atomic::AtomicUsize>,
    std::sync::Arc<std::sync::atomic::AtomicBool>,
    std::net::SocketAddr,
    std::thread::JoinHandle<()>,
) {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        },
    };
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let probes = Arc::new(AtomicUsize::new(0));
    let stop_flag = stop.clone();
    let probe_count = probes.clone();
    let server = std::thread::spawn(move || {
        let meta = r#"{"serverId":"srv-stacked-1706","apiContract":1,"serverVersion":"1.2.0-dev","capabilities":["sidecars","saved-profile-open"],"serversUsable":true,"serversManageable":true,"secretEntryAllowed":true,"ui":{"version":"1.2.0-dev","source":"bundled"}}"#;
        let probe_err = r#"{"error":"unreachable","code":"unreachable"}"#;
        while !stop_flag.load(Ordering::SeqCst) {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            if stop_flag.load(Ordering::SeqCst) {
                break;
            }
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let req = String::from_utf8_lossy(&buf);
            let path = req
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("");
            let (status, body) = if path.starts_with("/api/remote-servers/probe") {
                probe_count.fetch_add(1, Ordering::SeqCst);
                ("502 Bad Gateway", probe_err)
            } else if path.starts_with("/api/meta") {
                ("200 OK", meta)
            } else {
                ("200 OK", "{}")
            };
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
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
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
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
    (backend, probes, stop, addr, server)
}

#[cfg(not(target_arch = "wasm32"))]
fn fixture_remote_servers_json(count: usize) -> Vec<serde_json::Value> {
    (0..count)
        .map(|i| {
            serde_json::json!({
                "id": format!("srv-{i}"),
                "name": format!("Server {i}"),
                "baseUrl": format!("https://srv-{i}.local:9899"),
                "skipTlsVerify": false,
            })
        })
        .collect()
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn home_stacked_tall_browse_bounds_and_scrolls_internally() {
    use std::sync::atomic::Ordering;
    let (backend, _probes, stop, addr, server) = start_stacked_sidecar_probe_server();
    crate::strings::with_locale("en", || {
        let recents: Vec<_> = (0..20)
            .map(|i| {
                serde_json::json!({
                    "path": format!("/Users/alice/work/project-{i:02}"),
                    "lastAccessed": 100_000 - i * 1_000,
                })
            })
            .collect();
        let ten_servers = fixture_remote_servers_json(10);
        let mut s = connected_home_state();
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend.clone());
            l.server_id = Some("srv-stacked-1706".into());
            l.projects.clear();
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
                "recentFolders": recents,
                "remoteServers": ten_servers,
            }),
        );

        let mut rt = Runtime::new(s, crate::view, (390.0, 850.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.frame(0.02);

        let rect_of = |rt: &Runtime<State>, key: &str| {
            rt.elements()
                .into_iter()
                .find(|n| n.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing {key}"))
                .rect
        };

        let add_row_before = rect_of(&rt, "launcher-server-add-row");
        let sidecars_before = rect_of(&rt, "launcher-browse-sidecars");
        let scroll = rect_of(&rt, "launcher-browse-card-scroll");
        let first_row_before = rect_of(&rt, "browse");
        rt.wheel(
            scroll[0] + scroll[2] * 0.5,
            scroll[1] + scroll[3] * 0.5,
            -200.0,
        );
        rt.frame(0.02);
        let add_row_after = rect_of(&rt, "launcher-server-add-row");
        let first_row_after = rect_of(&rt, "browse");
        assert!(
            first_row_after[1] < first_row_before[1] - 10.0,
            "tall stacked Browse must scroll internally: before={first_row_before:?} after={first_row_after:?}"
        );
        assert!(
            (add_row_after[1] - add_row_before[1]).abs() <= 0.5,
            "server address must stay pinned while Browse scrolls: before={add_row_before:?} after={add_row_after:?}"
        );
        assert_eq!(rect_of(&rt, "launcher-browse-sidecars"), sidecars_before);
    });
    stop.store(true, Ordering::SeqCst);
    let _ = std::net::TcpStream::connect(addr);
    let _ = server.join();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn home_stacked_server_add_submit_press_holds_browse_height_for_mouse_and_touch() {
    use std::sync::atomic::Ordering;
    let (backend, probes, stop, addr, server) = start_stacked_sidecar_probe_server();
    let twenty_recents: Vec<_> = (0..20)
        .map(|i| {
            serde_json::json!({
                "path": format!("/Users/alice/work/project-{i:02}"),
                "lastAccessed": 100_000 - i * 1_000,
            })
        })
        .collect();
    let ten_servers = fixture_remote_servers_json(10);

    crate::strings::with_locale("en", || {
        for (delayed_recents, touch) in [(true, false), (false, false), (true, true), (false, true)]
        {
            let before_probes = probes.load(Ordering::SeqCst);
            let mut s = connected_home_state();
            if let Some(l) = s.screen.launcher_mut() {
                l.connection = Some(backend.clone());
                l.server_id = Some("srv-stacked-1706".into());
                l.projects.clear();
                l.version_meta = Some(launcher::VersionMeta {
                    servers_usable: Some(true),
                    servers_manageable: Some(true),
                    secret_entry_allowed: Some(true),
                    saved_profile_open: true,
                    local_request: Some(true),
                    ..Default::default()
                });
                l.server_add.input = rune::TextEdit::new("https://new-server.example");
            }
            settings::fixture_config(
                &mut s,
                &format!("http://{addr}/"),
                serde_json::json!({ "locale": "en", "multiBackend": true }),
            );
            if delayed_recents {
                settings::fixture_state(
                    &mut s,
                    serde_json::json!({
                        "locale": "en",
                        "recentFolders": [],
                        "remoteServers": ten_servers,
                    }),
                );
            } else {
                settings::fixture_state(
                    &mut s,
                    serde_json::json!({
                        "locale": "en",
                        "recentFolders": twenty_recents,
                        "remoteServers": [],
                    }),
                );
            }

            let mut rt = Runtime::new(s, crate::view, (390.0, 850.0), Env::new(false, 1.0));
            rt.frame(0.0);
            rt.frame(0.02);

            let (px, py) = rt
                .find(launcher::server_add::SUBMIT_KEY)
                .expect("missing submit button");

            if touch {
                rt.touch(1, rune::TouchPhase::Started, px, py, 0.1);
            } else {
                rt.pointer_move(px, py);
                rt.pointer_down(px, py);
            }
            rt.frame(0.02);
            assert!(
                rt.state
                    .screen
                    .launcher()
                    .unwrap()
                    .server_add
                    .browse_height_hold()
                    .is_some(),
                "pointer press on Submit must lock stacked Browse height (delayed_recents={delayed_recents}, touch={touch})"
            );

            // Async rows arrive while the pointer is still held down on Submit.
            let arrived_key = if delayed_recents {
                let recents = twenty_recents.clone();
                let servers = ten_servers.clone();
                rt.update(move |s, _| {
                    settings::fixture_state(
                        s,
                        serde_json::json!({
                            "locale": "en",
                            "recentFolders": recents,
                            "remoteServers": servers,
                        }),
                    );
                });
                recent::recent_row_key("/Users/alice/work/project-19")
            } else {
                let recents = twenty_recents.clone();
                let servers = ten_servers.clone();
                rt.update(move |s, _| {
                    settings::fixture_state(
                        s,
                        serde_json::json!({
                            "locale": "en",
                            "recentFolders": recents,
                            "remoteServers": servers,
                        }),
                    );
                });
                "launcher-saved-server-srv-9".to_owned()
            };
            rt.frame(0.02);
            rt.frame(0.02);
            assert!(
                rt.elements()
                    .iter()
                    .any(|n| n.key.as_deref() == Some(arrived_key.as_str())),
                "delayed rows must have rendered while pointer was held (delayed_recents={delayed_recents}, touch={touch})"
            );

            if touch {
                rt.touch(1, rune::TouchPhase::Ended, px, py, 0.15);
            } else {
                rt.pointer_up(px, py);
            }
            rt.frame(0.02);

            assert!(
                rt.state
                    .screen
                    .launcher()
                    .unwrap()
                    .server_add
                    .browse_height_hold()
                    .is_none(),
                "releasing pointer must clear Browse height lock (delayed_recents={delayed_recents}, touch={touch})"
            );

            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while std::time::Instant::now() < deadline {
                rt.update(|s, tx| {
                    launcher::poll(s, tx);
                });
                rt.frame(0.02);
                if probes.load(Ordering::SeqCst) > before_probes
                    && rt.elements().iter().any(|el| el.role == "alert")
                {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert_eq!(
                probes.load(Ordering::SeqCst),
                before_probes + 1,
                "submit click must fire exactly once (delayed_recents={delayed_recents}, touch={touch})"
            );
        }

        // Cancelled pointer press releases the height lock without submitting.
        let before_probes = probes.load(Ordering::SeqCst);
        let mut s = connected_home_state();
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend.clone());
            l.server_id = Some("srv-stacked-1706".into());
            l.projects.clear();
            l.version_meta = Some(launcher::VersionMeta {
                servers_usable: Some(true),
                servers_manageable: Some(true),
                secret_entry_allowed: Some(true),
                saved_profile_open: true,
                local_request: Some(true),
                ..Default::default()
            });
            l.server_add.input = rune::TextEdit::new("https://new-server.example");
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
                "recentFolders": [],
                "remoteServers": ten_servers,
            }),
        );
        let mut rt = Runtime::new(s, crate::view, (390.0, 850.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.frame(0.02);
        let submit = rt
            .elements()
            .into_iter()
            .find(|n| n.key.as_deref() == Some(launcher::server_add::SUBMIT_KEY))
            .expect("submit button")
            .rect;
        rt.pointer_down(submit[0] + submit[2] * 0.5, submit[1] + submit[3] * 0.5);
        rt.frame(0.02);
        assert!(
            rt.state
                .screen
                .launcher()
                .unwrap()
                .server_add
                .browse_height_hold()
                .is_some()
        );
        rt.cancel_pointer();
        rt.frame(0.02);
        assert!(
            rt.state
                .screen
                .launcher()
                .unwrap()
                .server_add
                .browse_height_hold()
                .is_none(),
            "cancelling pointer must release Browse height lock"
        );
        assert_eq!(probes.load(Ordering::SeqCst), before_probes);
    });

    stop.store(true, Ordering::SeqCst);
    let _ = std::net::TcpStream::connect(addr);
    let _ = server.join();
}
