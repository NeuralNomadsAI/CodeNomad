use super::*;

#[test]
fn home_browse_separates_sidecar_settings_from_sources_and_keeps_column_headers() {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
    };
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = stop.clone();
    let server = std::thread::spawn(move || {
        let meta = r#"{"serverId":"srv-sidecars","apiContract":1,"serverVersion":"1.2.0-dev","capabilities":["sidecars"],"ui":{"version":"1.2.0-dev","source":"bundled"}}"#;
        while !stop_flag.load(Ordering::SeqCst) {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            if stop_flag.load(Ordering::SeqCst) {
                break;
            }
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                meta.len(),
                meta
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
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    crate::strings::with_locale("fr", || {
        let mut s = connected_home_state();
        settings::fixture_state(
            &mut s,
            serde_json::json!({ "locale": "fr", "sidecarRecents": {"remote-proxy": 1} }),
        );
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend.clone());
            l.version_meta = Some(launcher::VersionMeta::fixture_local_servers());
        }
        settings::seed_sidecars_for_test(
            &mut s,
            vec![codenomad_client::sidecars::SideCar {
                id: "remote-proxy".into(),
                name: "Remote Proxy".into(),
                port: 8443,
                insecure: false,
                prefix_mode: codenomad_client::sidecars::PrefixMode::Strip,
                status: codenomad_client::sidecars::SideCarStatus::Stopped,
                created_at: "2026-01-01T00:00:00Z".into(),
                updated_at: "2026-01-01T00:00:00Z".into(),
            }],
        );

        let mut rt = Runtime::new(s, crate::view, (1120.0, 760.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.frame(0.02);
        let elements = rt.elements();

        // Only machines contribute to the Browse count.
        assert!(rt.find("recent-sidecar-remote-proxy").is_some());
        assert!(
            elements
                .iter()
                .any(|el| el.key.as_deref() == Some("launcher-browse-sidecars")),
            "SideCars settings shortcut must render in Browse root"
        );
        assert!(
            elements
                .iter()
                .all(|el| el.key.as_deref() != Some("launcher-sidecar-remote-proxy")),
            "SideCar rows must not render flat in Browse root"
        );
        assert!(
            elements
                .iter()
                .all(|el| el.key.as_deref() != Some("sidecars-catalog-add")),
            "+ Nouveau SideCar row must not render flat in Browse root"
        );
        let browse_count = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("launcher-browse-card-count"))
            .expect("browse count");
        assert_eq!(
            browse_count.text.as_deref(),
            Some("1 élément"),
            "the SideCars footer is not a machine"
        );

        let (x, y) = rt.find(launcher::server_add::INPUT_KEY).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        assert!(rt.state.screen.launcher().unwrap().server_add.input.focused);

        rt.update(|s, tx| {
            s.screen.launcher_mut().unwrap().authentication_required = true;
            launcher::poll(s, tx);
            tx.instant();
        });
        rt.frame(0.02);
        let auth_els = rt.elements();
        assert!(rt.find("recent-sidecar-remote-proxy").is_none());
        assert!(
            auth_els
                .iter()
                .all(|el| el.key.as_deref() != Some("launcher-browse-sidecars")),
            "SideCars settings shortcut must not render while authentication_required is true"
        );
        assert!(
            auth_els
                .iter()
                .all(|el| el.key.as_deref() != Some("launcher-sidecar-remote-proxy")),
            "SideCar rows must not render while authentication_required is true"
        );
        assert!(
            auth_els
                .iter()
                .all(|el| el.key.as_deref() != Some("sidecars-catalog-add")),
            "+ Nouveau SideCar must not render while authentication_required is true"
        );
        assert!(
            settings::sidecars_snapshot(&rt.state).is_empty(),
            "stale SideCars must be cleared when authentication_required becomes true"
        );
    });

    stop.store(true, Ordering::SeqCst);
    let _ = std::net::TcpStream::connect(addr);
    let _ = server.join();
}

#[test]
fn home_source_names_this_remote_or_paired_computer_and_keeps_remote_folders_off_the_local_picker()
{
    crate::strings::with_locale("en", || {
        let render = |mut s: State| {
            let path = "/Users/alice/work/alpha";
            let stale = "/other-device";
            let key = launcher::device_tabs::key("", "srv-1", stale, false);
            settings::fixture_state(
                &mut s,
                serde_json::json!({
                    "locale": "en",
                    "recentFolders": [{ "path": path, "lastAccessed": 5000 }],
                    "deviceTabs": {"mobile": {"rows": {(key.clone()): {
                        "key": key, "profile": "", "server": "srv-1", "path": stale,
                        "sidecar": false, "time": 5000
                    }}}}
                }),
            );
            if s.screen
                .launcher()
                .is_some_and(|l| l.saved_server.is_none() && launcher::remote_host(l))
            {
                launcher::menus::remember_recent(&mut s, "/phone-only", 6000);
                let rows = recent::collect_recent_entries(&s);
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0].path, path);
            }
            let mut rt = Runtime::new(s, crate::view, (1120.0, 800.0), Env::new(false, 1.0));
            rt.frame(0.0);
            rt.frame(0.02);
            rt.elements()
        };
        let check = |s: State, label: &str, other: &[&str]| {
            let els = render(s);
            let browse = els
                .iter()
                .find(|el| el.key.as_deref() == Some("browse"))
                .expect("browse row");
            assert_eq!(browse.label.as_deref(), Some(label));
            let prefix = format!("{label} ·");
            assert!(
                els.iter()
                    .any(|el| el.text.as_deref() == Some(prefix.as_str())),
                "recent row must show source prefix {prefix:?}"
            );
            assert!(
                els.iter()
                    .any(|el| el.role == "img" && el.label.as_deref() == Some(label)),
                "recent header must show the {label:?} source indicator"
            );
            for other in other {
                assert!(
                    els.iter().all(|el| el.label.as_deref() != Some(*other)
                        && el.text.as_deref() != Some(format!("{other} ·").as_str())),
                    "{other:?} must not appear alongside {label:?}"
                );
            }
        };
        let this_computer = t("folderSelection.browseMenu.thisComputer");
        let remote_computer = t("folderSelection.browseMenu.remoteComputer");
        let paired_computer = t("folderSelection.browseMenu.pairedComputer");
        assert_eq!(remote_computer, "Host computer");

        // Desktop loopback keeps "This computer" and this machine's folder picker.
        let local = connected_home_state();
        assert_eq!(
            launcher::local_picker(&local),
            crate::platform::folder_picker_available()
        );
        check(local, this_computer, &[remote_computer, paired_computer]);

        // A server reached from elsewhere: before its metadata (non-loopback address) and
        // once it reports localRequest: false.
        let mut remote = connected_home_state();
        if let Some(l) = remote.screen.launcher_mut() {
            l.connection = Some(
                crate::backend::Backend::unauthenticated("https://workstation.example:9898/")
                    .unwrap(),
            );
        }
        assert!(!launcher::local_picker(&remote));
        check(remote, remote_computer, &[this_computer, paired_computer]);
        let mut remote = connected_home_state();
        if let Some(l) = remote.screen.launcher_mut() {
            l.version_meta = Some(launcher::VersionMeta {
                server_version: Some("1.2.1".into()),
                local_request: Some(false),
                ..Default::default()
            });
        }
        assert!(!launcher::local_picker(&remote));
        check(remote, remote_computer, &[this_computer, paired_computer]);

        // A server that reports no localRequest keeps the address check.
        let mut remote = connected_home_state();
        if let Some(l) = remote.screen.launcher_mut() {
            l.connection = Some(
                crate::backend::Backend::unauthenticated("https://workstation.example:9898/")
                    .unwrap(),
            );
            l.version_meta = Some(launcher::VersionMeta {
                server_version: Some("1.2.1".into()),
                ..Default::default()
            });
        }
        assert!(!launcher::local_picker(&remote));

        // A saved server profile, reached through a local relay address, keeps its name.
        let mut saved = connected_home_state();
        if let Some(l) = saved.screen.launcher_mut() {
            l.saved_server = Some(launcher::saved_server::Selection::fixture_connected(
                codenomad_client::settings::servers::RemoteServerProfile {
                    id: "saved-b".into(),
                    name: "Saved B".into(),
                    base_url: "https://saved-b.example:9898".into(),
                    skip_tls_verify: false,
                    tls_pin: None,
                    ssh: None,
                    extra: Default::default(),
                },
                holding_backend(),
                "srv-saved-b".into(),
            ));
        }
        assert!(!launcher::local_picker(&saved));
        let saved_els = render(saved);
        assert!(
            saved_els
                .iter()
                .any(|el| el.key.as_deref() == Some("browse")),
            "permanent Sources list keeps This computer visible while a saved server is selected"
        );
        assert_eq!(
            saved_els
                .iter()
                .find(|el| el.key.as_deref() == Some("saved-server-info"))
                .and_then(|el| el.label.as_deref()),
            Some("Saved B")
        );

        // A paired device names the computer it remote-controls.
        #[cfg(not(target_arch = "wasm32"))]
        {
            let mut paired = connected_home_state();
            if let Some(l) = paired.screen.launcher_mut() {
                l.connection = Some(
                    crate::backend::Backend::connect_with_device_cookie(
                        "https://studio.tailnet.ts.net",
                        "0123456789abcdef0123456789abcdef",
                    )
                    .unwrap(),
                );
                l.saved_pairing_origin = Some("https://studio.tailnet.ts.net".into());
            }
            assert!(!launcher::local_picker(&paired));
            check(paired, paired_computer, &[this_computer, remote_computer]);
        }
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn home_browse_lists_saved_servers_between_this_computer_and_sidecars_and_opens_them() {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
    };
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = stop.clone();
    let server = std::thread::spawn(move || {
        let meta = r#"{"serverId":"srv-browse","apiContract":1,"serverVersion":"1.2.0-dev","localRequest":true,"serversUsable":true,"serversManageable":true,"secretEntryAllowed":true,"capabilities":["sidecars","saved-profile-open"],"ui":{"version":"1.2.0-dev","source":"bundled"}}"#;
        while !stop_flag.load(Ordering::SeqCst) {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            if stop_flag.load(Ordering::SeqCst) {
                break;
            }
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            if req.starts_with("GET /api/events") {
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
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                meta.len(),
                meta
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
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    crate::strings::with_locale("en", || {
        let mut s = connected_home_state();
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend.clone());
            l.server_id = Some("srv-browse".into());
            l.version_meta = Some(launcher::VersionMeta {
                servers_usable: Some(true),
                servers_manageable: Some(true),
                secret_entry_allowed: Some(false),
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
                "remoteServers": [
                    {
                        "id": "srv-studio",
                        "name": "Studio",
                        "baseUrl": "https://studio.local:9899",
                        "skipTlsVerify": false
                    },
                    {
                        "id": "srv-unnamed",
                        "name": "",
                        "baseUrl": "https://build.local:9899",
                        "skipTlsVerify": false
                    }
                ]
            }),
        );
        settings::seed_sidecars_for_test(
            &mut s,
            vec![codenomad_client::sidecars::SideCar {
                id: "docs".into(),
                name: "Docs".into(),
                port: 3000,
                insecure: true,
                prefix_mode: codenomad_client::sidecars::PrefixMode::Strip,
                status: codenomad_client::sidecars::SideCarStatus::Stopped,
                created_at: "2026-01-01T00:00:00Z".into(),
                updated_at: "2026-01-01T00:00:00Z".into(),
            }],
        );

        let mut rt = Runtime::new(s, crate::view, (1120.0, 760.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.frame(0.02);

        let ordered_keys: Vec<_> = rt
            .elements()
            .into_iter()
            .filter_map(|el| el.key)
            .filter(|key| {
                matches!(
                    key.as_str(),
                    "browse"
                        | "launcher-saved-server-srv-studio"
                        | "launcher-saved-server-srv-unnamed"
                        | "launcher-browse-sidecars"
                )
            })
            .collect();
        assert_eq!(
            ordered_keys,
            vec![
                "browse",
                "launcher-saved-server-srv-studio",
                "launcher-saved-server-srv-unnamed",
                "launcher-browse-sidecars",
            ],
            "saved servers must appear after This computer and before SideCars settings shortcut"
        );

        let a11y = rt.accessibility_json().to_string();
        assert!(
            a11y.contains("3 items"),
            "Browse count must include This computer + 2 saved servers: {a11y}"
        );
        assert!(
            a11y.contains("Open a project on Studio")
                && a11y.contains("Open a project on build.local"),
            "saved server rows must expose localized accessible labels and fallback display names: {a11y}"
        );

        // Clicking a saved server row selects it with host-policy allow_secrets=false while
        // keeping the permanent Sources list and server-add toolbar visible in Browse.
        let (sx, sy) = rt.find("launcher-saved-server-srv-studio").unwrap();
        rt.pointer_down(sx, sy);
        rt.pointer_up(sx, sy);
        rt.frame(0.02);
        rt.frame(0.02);
        {
            let l = rt.state.screen.launcher().unwrap();
            let selected = l
                .saved_server
                .as_ref()
                .expect("clicking saved server row must select it");
            assert_eq!(selected.profile.id, "srv-studio");
            assert!(
                !selected.allows_secrets(),
                "allow_secrets must follow host policy (false when secret_entry_allowed is false)"
            );
        }
        assert!(
            rt.find("browse").is_some()
                && rt.find("launcher-saved-server-srv-studio").is_some()
                && rt.find("launcher-saved-server-srv-unnamed").is_some()
                && rt.find(launcher::server_add::INPUT_KEY).is_some(),
            "permanent Sources list and server-add toolbar must stay visible while a saved server is selected"
        );

        // Clicking This computer returns to local in 1 click.
        let (bx, by) = rt.find("browse").expect("This computer row");
        rt.pointer_down(bx, by);
        rt.pointer_up(bx, by);
        rt.frame(0.02);
        rt.frame(0.02);
        assert!(
            rt.state.screen.launcher().unwrap().saved_server.is_none(),
            "clicking This computer must clear saved_server selection"
        );
        assert!(
            rt.find("launcher-saved-server-srv-studio").is_some()
                && rt.find("launcher-saved-server-srv-unnamed").is_some(),
            "Sources list must keep saved servers visible on local Home"
        );

        // With secret_entry_allowed=true, selecting passes allow_secrets=true.
        rt.update(|s, _| {
            if let Some(meta) = s.screen.launcher_mut().unwrap().version_meta.as_mut() {
                meta.secret_entry_allowed = Some(true);
            }
        });
        rt.frame(0.02);
        let (sx, sy) = rt.find("launcher-saved-server-srv-studio").unwrap();
        rt.pointer_down(sx, sy);
        rt.pointer_up(sx, sy);
        rt.frame(0.02);
        rt.frame(0.02);
        assert!(
            rt.state
                .screen
                .launcher()
                .unwrap()
                .saved_server
                .as_ref()
                .unwrap()
                .allows_secrets(),
            "allow_secrets must be true when host policy allows secret entry"
        );
    });

    stop.store(true, Ordering::SeqCst);
    let _ = std::net::TcpStream::connect(addr);
    let _ = server.join();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn paired_browse_lists_active_device_first_even_when_empty() {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
    };
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = stop.clone();
    let server = std::thread::spawn(move || {
        let meta = r#"{"serverId":"srv-paired","apiContract":1,"serverVersion":"1.2.0-dev","localRequest":false,"capabilities":["device-tabs"],"ui":{"version":"1.2.0-dev","source":"bundled"}}"#;
        while !stop_flag.load(Ordering::SeqCst) {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            if stop_flag.load(Ordering::SeqCst) {
                break;
            }
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                meta.len(),
                meta
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    let backend = crate::backend::Backend::connect_with_device_cookie_for_loopback_test(
        &format!("http://{addr}"),
        "https://studio.tailnet.ts.net",
        "0123456789abcdef0123456789abcdef",
    )
    .unwrap();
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
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    let other_phone = "11111111-2222-4333-8444-555555555555";
    let other_key = format!("launcher-device-{other_phone}");
    crate::strings::with_locale("en", || {
        // Paired client with empty recents and non-empty computer recents keeps caller first.
        let mut s = connected_home_state();
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend.clone());
            l.server_id = Some("srv-paired".into());
            l.saved_pairing_origin = Some("https://studio.tailnet.ts.net".into());
            l.version_meta = Some(launcher::VersionMeta {
                server_version: Some("1.2.0-dev".into()),
                local_request: Some(false),
                ..Default::default()
            });
        }
        settings::fixture_state(
            &mut s,
            serde_json::json!({
                "locale": "en",
                "recentFolders": [{ "path": "/pc-only", "lastAccessed": 5000 }],
                "deviceTabs": {
                    (other_phone): { "os": "android", "deviceName": "Other phone" }
                }
            }),
        );
        let mut rt = Runtime::new(s, crate::view, (390.0, 844.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.frame(0.02);

        let ordered_keys: Vec<_> = rt
            .elements()
            .into_iter()
            .filter_map(|el| el.key)
            .filter(|k| {
                matches!(k.as_str(), "launcher-device-mobile" | "browse") || k == &other_key
            })
            .collect();
        assert_eq!(
            ordered_keys,
            vec!["launcher-device-mobile", "browse", other_key.as_str()]
        );
        let (_, mobile_y) = rt.find("launcher-device-mobile").expect("mobile row");
        let (_, browse_y) = rt.find("browse").expect("paired computer row");
        let (_, other_y) = rt.find(&other_key).expect("other paired phone row");
        assert!(mobile_y < browse_y && browse_y < other_y);
        assert_eq!(
            launcher::device_tabs::source(rt.state.screen.launcher().unwrap()),
            "mobile"
        );
        assert!(recent::collect_recent_entries(&rt.state).is_empty());

        // Unpaired computer keeps This computer above paired devices.
        #[cfg(not(mobile))]
        {
            let mut local = connected_home_state();
            settings::fixture_state(
                &mut local,
                serde_json::json!({
                    "locale": "en",
                    "deviceTabs": {
                        (other_phone): { "os": "android", "deviceName": "Other phone" }
                    }
                }),
            );
            let mut local_rt =
                Runtime::new(local, crate::view, (1120.0, 760.0), Env::new(false, 1.0));
            local_rt.frame(0.0);
            local_rt.frame(0.02);
            let (_, local_browse_y) = local_rt.find("browse").expect("computer row");
            let (_, local_other_y) = local_rt.find(&other_key).expect("paired phone row");
            assert!(local_browse_y < local_other_y);
        }
    });

    stop.store(true, Ordering::SeqCst);
    let _ = std::net::TcpStream::connect(addr);
    let _ = server.join();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn browse_orders_other_devices_by_most_recent_activity_under_caller_and_host() {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
    };
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = stop.clone();
    let server = std::thread::spawn(move || {
        let meta = r#"{"serverId":"srv-order","apiContract":1,"serverVersion":"1.2.0-dev","localRequest":false,"capabilities":["device-tabs"],"ui":{"version":"1.2.0-dev","source":"bundled"}}"#;
        while !stop_flag.load(Ordering::SeqCst) {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            if stop_flag.load(Ordering::SeqCst) {
                break;
            }
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                meta.len(),
                meta
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    let backend = crate::backend::Backend::connect_with_device_cookie_for_loopback_test(
        &format!("http://{addr}"),
        "https://studio.tailnet.ts.net",
        "0123456789abcdef0123456789abcdef",
    )
    .unwrap();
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
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    let id_zero = "00000000-0000-4000-8000-000000000000";
    let id_old = "11111111-1111-4111-8111-111111111111";
    let id_open = "22222222-2222-4222-8222-222222222222";
    let id_new = "ffffffff-ffff-4fff-8fff-ffffffffffff";
    let srv_old = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let srv_new = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";

    crate::strings::with_locale("en", || {
        let mut s = connected_home_state();
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend.clone());
            l.server_id = Some("srv-order".into());
            l.saved_pairing_origin = Some("https://studio.tailnet.ts.net".into());
            l.version_meta = Some(launcher::VersionMeta {
                server_version: Some("1.2.0-dev".into()),
                local_request: Some(false),
                ..Default::default()
            });
        }
        settings::fixture_state(
            &mut s,
            serde_json::json!({
                "locale": "en",
                "deviceTabs": {
                    (id_zero): { "os": "android", "deviceName": "Zero" },
                    (id_old): { "os": "windows", "deviceName": "Old", "rows": { "r1": { "time": 100 } } },
                    (id_open): { "os": "linux", "deviceName": "OpenOnly", "open": [{ "time": 500 }] },
                    (id_new): { "os": "macos", "deviceName": "Newest", "rows": { "r2": { "time": 900 } } }
                }
            }),
        );
        let mut rt = Runtime::new(s, crate::view, (1120.0, 800.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.frame(0.02);

        let browse_el = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("browse"))
            .expect("browse row");
        assert_eq!(browse_el.label.as_deref(), Some("Host computer"));

        let y = |k: &str| rt.find(k).expect(k).1;
        let mobile_y = y("launcher-device-mobile");
        let browse_y = y("browse");
        let new_y = y(&format!("launcher-device-{id_new}"));
        let open_y = y(&format!("launcher-device-{id_open}"));
        let old_y = y(&format!("launcher-device-{id_old}"));
        let zero_y = y(&format!("launcher-device-{id_zero}"));
        assert!(
            mobile_y < browse_y
                && browse_y < new_y
                && new_y < open_y
                && open_y < old_y
                && old_y < zero_y,
            "expected caller < Host computer < newest < open-only < old < zero"
        );

        // Saved-server devices stay after home devices and sort by activity descending.
        let profile: codenomad_client::settings::servers::RemoteServerProfile =
            serde_json::from_value(serde_json::json!({
                "id": "studio", "name": "Studio", "baseUrl": "https://studio.example:9898"
            }))
            .unwrap();
        let selection = launcher::saved_server::Selection::fixture_connected(
            profile,
            backend.clone(),
            "srv-studio".into(),
        );
        *selection.recent_folders.lock().unwrap() = launcher::remote_recents::snapshot(
            serde_json::json!({
                "deviceTabs": {
                    (srv_old): { "os": "linux", "deviceName": "SrvOld", "rows": { "a": { "time": 200 } } },
                    (srv_new): { "os": "android", "deviceName": "SrvNew", "rows": { "b": { "time": 800 } } }
                }
            }),
        );
        rt.state.screen.launcher_mut().unwrap().saved_server = Some(selection);
        let ordered_ids: Vec<_> =
            launcher::device_tabs::devices(&rt.state, rt.state.screen.launcher().unwrap())
                .into_iter()
                .map(|d| (d.id, d.home))
                .collect();
        assert_eq!(
            ordered_ids,
            vec![
                ("mobile".into(), true),
                (id_new.into(), true),
                (id_open.into(), true),
                (id_old.into(), true),
                (id_zero.into(), true),
                (srv_new.into(), false),
                (srv_old.into(), false),
            ]
        );
    });

    stop.store(true, Ordering::SeqCst);
    let _ = std::net::TcpStream::connect(addr);
    let _ = server.join();
}
