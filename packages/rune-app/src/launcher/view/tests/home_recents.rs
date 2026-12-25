use super::*;

#[test]
fn recent_folder_display_and_keys_match_solid_contract() {
    let split = |p| {
        let (base, dir) = recent::split_folder_path(p);
        (base.into_owned(), dir)
    };
    assert_eq!(
        split("/Users/alice/work/app"),
        ("app".into(), "/Users/alice/work")
    );
    assert_eq!(split("D:\\CodeNomad\\"), ("CodeNomad".into(), "D:"));
    assert_eq!(split("C:\\"), ("C:\\".into(), ""));
    assert_eq!(split("/"), ("/".into(), ""));
    assert_eq!(
        split("\\\\srv\\share\\repo"),
        ("repo".into(), "\\\\srv\\share")
    );
    assert_eq!(
        recent::project_display_name("/Users/alice/work/app", None),
        "app"
    );
    assert_eq!(
        recent::project_display_name("/Users/alice/work/app", Some("  Custom App  ")),
        "Custom App"
    );
    assert_eq!(recent::display_path("/Users/alice/work/app"), "~/work/app");
    assert_eq!(recent::display_path("/home/bob/src"), "~/src");
    assert_eq!(
        recent::display_path("C:\\Users\\Admin\\CodeNomad"),
        "~\\CodeNomad"
    );
    assert_eq!(
        recent::display_path("C:/Users/Admin/CodeNomad"),
        "~/CodeNomad"
    );
    assert_eq!(recent::display_path("D:\\CodeNomad"), "D:\\CodeNomad");

    assert_eq!(recent::split_folder_path("C:/").0.as_ref(), "C:\\");
    assert_eq!(recent::display_path("/Users/"), "/Users/");
    assert_eq!(recent::display_path("/Users//alice"), "/Users//alice");
    assert_eq!(
        recent::path_menu_key("C:/Users/Alice/Repo/"),
        recent::path_menu_key("c:\\users\\alice\\repo")
    );
    assert_eq!(
        recent::recent_row_key("C:/Users/Alice/Repo/"),
        recent::recent_row_key("c:\\users\\alice\\repo")
    );
    assert_eq!(
        recent::open_badge_key("C:/Users/Alice/Repo/"),
        recent::open_badge_key("c:\\users\\alice\\repo")
    );

    crate::strings::with_locale("en", || {
        assert_eq!(recent::format_item_count(1), "1 item");
        assert_eq!(recent::format_item_count(3), "3 items");
        assert_eq!(recent::format_relative_time(10_000, 15_000), "just now");
        assert_eq!(recent::format_relative_time(0, 5 * 60_000), "5m ago");
        assert_eq!(recent::format_relative_time(0, 2 * 3_600_000), "2h ago");
        assert_eq!(recent::format_relative_time(0, 3 * 86_400_000), "3d ago");
    });
}

#[test]
fn rendered_recent_actions_stay_bound_to_the_browsed_server() {
    for key in [
        recent::open_badge_key("/Users/alice/work/alpha"),
        "project-p-alpha".to_owned(),
    ] {
        let mut s = connected_home_state();
        s.screen.launcher_mut().unwrap().version_meta =
            Some(launcher::VersionMeta::fixture_local_servers());
        let recents = settings::recent_folders_raw(&s).unwrap();
        settings::fixture_state(
            &mut s,
            serde_json::json!({
                "recentFolders": recents,
                "remoteServers": [{"id":"studio", "name":"Studio", "baseUrl":"https://studio.test"}]
            }),
        );
        let mut rt = Runtime::new(s, crate::view, (1040.0, 720.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.frame(0.02);
        assert!(rt.find("launcher-saved-server-studio").is_some());
        let (x, y) = rt.find(&key).unwrap();
        let remote = launcher::saved_server::Selection::fixture_connected(
            settings::remote_servers_snapshot(&rt.state).remove(0),
            holding_backend(),
            "studio".into(),
        );
        assert!(launcher::saved_server::activate(
            rt.state.screen.launcher_mut().unwrap(),
            Some(remote)
        ));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        assert!(workspace::active_workspace(&rt.state).is_none(), "{key}");
        assert!(!rt.state.screen.launcher().unwrap().pending, "{key}");
    }
}

#[test]
fn home_view_open_badge_switches_tab_and_recent_menu_renames_and_removes() {
    let mut rt = Runtime::new(
        connected_home_state(),
        crate::view,
        (1040.0, 720.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    rt.frame(0.02);

    // Alpha is open in tab-0; beta is closed -> only alpha gets the OPEN badge.
    assert!(crate::shell::launcher_replaces_project(&rt.state));
    let alpha_open_key = recent::open_badge_key("/Users/alice/work/alpha");
    let beta_open_key = recent::open_badge_key("/Users/alice/work/beta");
    assert!(rt.find(&alpha_open_key).is_some());
    assert!(rt.find(&beta_open_key).is_none());

    // Open menu on beta by stable path key, click Rename, reject empty commit, then commit new name.
    let beta_menu = recent::path_menu_key("/Users/alice/work/beta");
    let beta_trigger = format!("{beta_menu}:trigger");
    let (mx, my) = rt.find(&beta_trigger).unwrap();
    rt.pointer_down(mx, my);
    rt.pointer_up(mx, my);
    rt.frame(0.02);
    let (rx, ry) = rt
        .find(&format!("{beta_menu}:item:rename"))
        .expect("rename item in recent actions menu");
    rt.pointer_down(rx, ry);
    rt.pointer_up(rx, ry);
    rt.frame(0.02);
    rt.update(|s, tx| {
        launcher::poll(s, tx);
    });
    rt.frame(0.02);
    assert!(
        crate::shell::tab_rename::is_open(&rt.state),
        "Rename action must open shared ProjectRenameDialog"
    );
    // Clearing to whitespace and committing keeps the dialog open on a recent folder.
    rt.key(rune::KeyEvent {
        key: rune::Key::Text("   ".into()),
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    rt.update(crate::shell::tab_rename::commit);
    rt.frame(0.02);
    assert!(
        crate::shell::tab_rename::is_open(&rt.state),
        "Empty rename on recent folder must keep dialog open"
    );
    rt.key(rune::KeyEvent {
        key: rune::Key::Text("Beta Custom".into()),
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    rt.update(crate::shell::tab_rename::commit);
    rt.frame(0.02);
    assert!(!crate::shell::tab_rename::is_open(&rt.state));
    let beta_entry = recent::collect_recent_entries(&rt.state)
        .into_iter()
        .find(|e| e.path == "/Users/alice/work/beta")
        .unwrap();
    assert_eq!(beta_entry.display_name, "Beta Custom");

    // Empty rename input leaves existing custom name intact.
    launcher::rename_recent(&mut rt.state, "/Users/alice/work/beta", "   ");
    let beta_after_empty = recent::collect_recent_entries(&rt.state)
        .into_iter()
        .find(|e| e.path == "/Users/alice/work/beta")
        .unwrap();
    assert_eq!(beta_after_empty.display_name, "Beta Custom");

    // Open menu on beta again and Remove from recent.
    let (mx, my) = rt.find(&beta_trigger).unwrap();
    rt.pointer_down(mx, my);
    rt.pointer_up(mx, my);
    rt.frame(0.02);
    let (dx, dy) = rt
        .find(&format!("{beta_menu}:item:remove"))
        .expect("remove item in recent actions menu");
    rt.pointer_down(dx, dy);
    rt.pointer_up(dx, dy);
    rt.frame(0.02);
    rt.update(|s, tx| {
        launcher::poll(s, tx);
    });
    rt.frame(0.02);
    assert!(
        recent::collect_recent_entries(&rt.state)
            .iter()
            .all(|e| e.path != "/Users/alice/work/beta"),
        "Removed project must disappear from recent entries"
    );

    // Clicking the OPEN badge on alpha switches away from the blank New tab to tab-0.
    assert!(
        workspace::active_workspace(&rt.state).is_none(),
        "Blank New tab must be active before clicking OPEN badge"
    );
    let alpha_tab_key = workspace::open_tab_for_folder(&rt.state, "/Users/alice/work/alpha")
        .expect("alpha open tab key");
    let (ox, oy) = rt.find(&alpha_open_key).unwrap();
    rt.pointer_down(ox, oy);
    rt.pointer_up(ox, oy);
    rt.frame(0.02);
    assert_eq!(
        workspace::active_workspace(&rt.state).map(|(key, w)| (key, w.folder.as_str())),
        Some((alpha_tab_key.as_str(), "/Users/alice/work/alpha")),
        "OPEN badge must switch the active tab from the blank tab to alpha"
    );
    assert!(
        !crate::shell::launcher_replaces_project(&rt.state),
        "Home view must give way to the selected open project tab"
    );

    // Opening a fresh blank tab and clicking the alpha recent ROW (not its OPEN badge)
    // must open a second independent occurrence instead of switching back to tab-0.
    rt.update(|s, tx| {
        workspace::new_tab(s, tx);
    });
    rt.frame(0.02);
    assert_eq!(rt.state.workspace.as_ref().unwrap().tab_count(), 3);
    assert!(workspace::active_workspace(&rt.state).is_none());
    let alpha_row_key = "project-p-alpha";
    let (rx, ry) = rt.find(alpha_row_key).expect("alpha recent row");
    rt.pointer_down(rx, ry);
    rt.pointer_up(rx, ry);
    rt.frame(0.02);
    assert!(
        workspace::active_workspace(&rt.state).is_none(),
        "clicking the recent row must stay on the blank tab to open an independent occurrence"
    );
    assert_eq!(
        rt.state.screen.launcher().map(|l| l.folder.text.as_str()),
        Some("/Users/alice/work/alpha")
    );
    assert!(
        rt.state.screen.launcher().is_some_and(|l| l.pending),
        "clicking the recent row for an already-open project must start opening a second tab"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn home_view_recents_sort_and_patch_persistence_coalescing_and_rollback() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    };

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().unwrap();
    let patches: Arc<Mutex<Vec<serde_json::Value>>> = Arc::new(Mutex::new(Vec::new()));
    let fail_next = Arc::new(AtomicBool::new(false));
    let gate_first = Arc::new(AtomicBool::new(false));
    let (gate_tx, gate_rx) = mpsc::channel::<()>();
    let (entered_tx, entered_rx) = mpsc::channel::<()>();

    let mut s = connected_home_state();
    let backend = crate::backend::Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
    s.screen.launcher_mut().unwrap().connection = Some(backend);
    let mut saved = serde_json::json!({
        "recentFolders": [
            { "path": "/Users/alice/work/alpha", "lastAccessed": 1000, "projectName": "Alpha Saved" },
            { "path": "/Users/alice/work/gamma", "lastAccessed": 5000 },
            { "path": "/Users/alice/work/beta", "lastAccessed": 3000, "projectName": "Beta Saved" }
        ]
    });
    settings::fixture_state(&mut s, saved.clone());

    let patches_srv = patches.clone();
    let fail_srv = fail_next.clone();
    let gate_srv = gate_first.clone();
    std::thread::spawn(move || {
        while let Ok((mut stream, _)) = listener.accept() {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let mut header_end = None;
            let mut content_len = 0usize;
            loop {
                let Ok(n) = stream.read(&mut chunk) else {
                    break;
                };
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                if header_end.is_none()
                    && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    header_end = Some(pos + 4);
                    let headers = String::from_utf8_lossy(&buf[..pos]);
                    for line in headers.lines() {
                        if let Some((k, v)) = line.split_once(':')
                            && k.trim().eq_ignore_ascii_case("content-length")
                        {
                            content_len = v.trim().parse().unwrap_or(0);
                        }
                    }
                }
                if let Some(end) = header_end
                    && buf.len() >= end + content_len
                {
                    break;
                }
            }
            let Some(end) = header_end else {
                continue;
            };
            let patch = buf.starts_with(b"PATCH /api/storage/state/ui ");
            if patch && gate_srv.swap(false, Ordering::SeqCst) {
                let _ = entered_tx.send(());
                let _ = gate_rx.recv();
            }
            let should_fail = patch && fail_srv.swap(false, Ordering::SeqCst);
            if patch {
                let body: serde_json::Value =
                    serde_json::from_slice(&buf[end..end + content_len]).unwrap();
                patches_srv.lock().unwrap().push(body.clone());
                if !should_fail {
                    saved = body;
                }
            }
            let response = if should_fail {
                "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".to_owned()
            } else {
                let payload = saved.to_string();
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    payload.len(),
                    payload
                )
            };
            let _ = stream.write_all(response.as_bytes());
        }
    });

    // 1. Entries must sort by lastAccessed descending regardless of input order.
    let entries = recent::collect_recent_entries(&s);
    let paths: Vec<&str> = entries.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(
        paths,
        vec![
            "/Users/alice/work/gamma",
            "/Users/alice/work/beta",
            "/Users/alice/work/alpha",
        ],
        "Recent entries must sort newest lastAccessed first"
    );
    assert_eq!(entries[1].display_name, "Beta Saved");
    assert_eq!(entries[2].display_name, "Alpha Saved");

    let mut rt = Runtime::new(s, crate::view, (1040.0, 720.0), Env::new(false, 1.0));
    rt.frame(0.0);

    // 2. Renaming an open tab via tab_rename persists projectName to recentFolders.
    let alpha_tab = workspace::open_tab_for_folder(&rt.state, "/Users/alice/work/alpha")
        .expect("alpha open tab");
    rt.update(|s, tx| {
        assert!(crate::shell::tab_rename::open_for_tab(s, &alpha_tab, tx));
    });
    rt.frame(0.02);
    rt.key(rune::KeyEvent {
        key: rune::Key::Text("Alpha Persisted".into()),
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    rt.update(crate::shell::tab_rename::commit);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        let mut settled = false;
        rt.update(|s, tx| {
            if launcher::poll(s, tx) && s.screen.launcher().unwrap().custom_names.is_empty() {
                settled = true;
            }
        });
        if settled {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(
        rt.state.screen.launcher().unwrap().custom_names.is_empty(),
        "custom_names must clear once server PATCH settles"
    );
    let persisted = settings::recent_folders(&rt.state);
    assert_eq!(
        persisted
            .iter()
            .find(|(p, _, _)| p == "/Users/alice/work/alpha")
            .and_then(|(_, _, name)| name.as_deref()),
        Some("Alpha Persisted")
    );

    // 3. Back-to-back mutations while a PATCH is in flight coalesce without dropping either edit.
    gate_first.store(true, Ordering::SeqCst);
    launcher::rename_recent(&mut rt.state, "/Users/alice/work/beta", "Beta V2");
    entered_rx
        .recv_timeout(std::time::Duration::from_secs(30))
        .expect("first PATCH reached server");
    rt.update(|s, tx| {
        launcher::remove_recent(s, "/Users/alice/work/gamma", tx);
    });
    gate_tx.send(()).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        rt.update(|s, tx| {
            launcher::poll(s, tx);
        });
        let settled = {
            let l = rt.state.screen.launcher().unwrap();
            l.custom_names.is_empty() && l.removed_recents.is_empty()
        };
        let count = patches.lock().unwrap().len();
        if settled && count >= 3 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let last_patch = patches.lock().unwrap().last().cloned().unwrap();
    let last_rows = last_patch["recentFolders"].as_array().unwrap();
    assert!(
        last_rows
            .iter()
            .all(|row| row["path"] != "/Users/alice/work/gamma"),
        "coalesced final PATCH must drop removed gamma"
    );
    assert_eq!(
        last_rows
            .iter()
            .find(|row| row["path"] == "/Users/alice/work/beta")
            .and_then(|row| row["projectName"].as_str()),
        Some("Beta V2"),
        "coalesced final PATCH must preserve beta rename"
    );

    // 4. HTTP 500 rejection rolls back optimistic custom_names and emits a settings error toast.
    fail_next.store(true, Ordering::SeqCst);
    launcher::rename_recent(&mut rt.state, "/Users/alice/work/beta", "Broken Rename");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        let mut rolled_back = false;
        rt.update(|s, tx| {
            if launcher::poll(s, tx) && s.screen.launcher().unwrap().custom_names.is_empty() {
                rolled_back = true;
            }
        });
        if rolled_back {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let beta_after_fail = recent::collect_recent_entries(&rt.state)
        .into_iter()
        .find(|e| e.path == "/Users/alice/work/beta")
        .unwrap();
    assert_eq!(
        beta_after_fail.display_name, "Beta V2",
        "Rejected PATCH must roll back optimistic rename to last saved name"
    );
    assert!(
        rt.state
            .notifications
            .queued_messages()
            .iter()
            .any(|(cat, body)| {
                *cat == crate::shell::notifications::Category::Settings
                    && body == t("settings.preferenceSaveFailed")
            }),
        "Rejected PATCH must emit a settings failure notification"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn home_view_loads_meta_temporary_button_and_scrolls_20_recents_within_viewport() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = stop.clone();
    let server = std::thread::spawn(move || {
        let meta = r#"{"serverId":"srv-fidelity","apiContract":1,"serverVersion":"1.2.0-dev-test","capabilities":["temporary-workspaces"],"ui":{"version":"1.2.0-dev-test","source":"bundled"}}"#;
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
            let body = if path.starts_with("/api/meta") {
                meta
            } else {
                "{}"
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

    let mut recent_rows = Vec::new();
    for i in 0..20 {
        recent_rows.push(serde_json::json!({
            "path": format!("/Users/alice/work/project-{i:02}"),
            "lastAccessed": 100_000 - i * 1_000,
        }));
    }

    let build_state = || {
        let s = connected_home_state();
        let mut rt = Runtime::new(s, crate::view, (610.0, 1016.0), Env::new(false, 1.0));
        rt.update(|s, tx| {
            launcher::apply_connected(
                s,
                backend.clone(),
                Some(Vec::new()),
                "srv-fidelity".into(),
                None,
                tx,
            );
            workspace::new_tab(s, tx);
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while std::time::Instant::now() < deadline {
            rt.update(|s, tx| {
                launcher::poll(s, tx);
            });
            if rt.state.screen.launcher().unwrap().version_meta.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            rt.state.screen.launcher().unwrap().version_meta.is_some(),
            "version_meta must load from /api/meta"
        );
        settings::fixture_state(
            &mut rt.state,
            serde_json::json!({ "locale": "en", "recentFolders": recent_rows }),
        );
        rt.state
    };

    struct ServerGuard {
        stop: Arc<AtomicBool>,
        addr: std::net::SocketAddr,
        handle: Option<std::thread::JoinHandle<()>>,
    }
    impl Drop for ServerGuard {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            let _ = std::net::TcpStream::connect(self.addr);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }
    let _guard = ServerGuard {
        stop,
        addr,
        handle: Some(server),
    };
    crate::strings::with_locale("en", || {
        for (w, h) in [(610.0, 1016.0), (1120.0, 800.0)] {
            let mut rt = Runtime::new(build_state(), crate::view, (w, h), Env::new(false, 1.0));
            rt.frame(0.0);
            rt.frame(0.02);

            let elements = rt.elements();
            let find_el = |key: &str| {
                elements
                    .iter()
                    .find(|n| n.key.as_deref() == Some(key))
                    .unwrap_or_else(|| panic!("missing {key} at {w}x{h}"))
            };

            // Temporary tab button mounts when server advertises temporary-workspaces.
            let _ = find_el("new-temporary-tab");

            // /api/meta populated version pill.
            let pill_y_before = find_el("launcher-version-pill").rect[1];
            let expected_pill = "App 1.2.0-dev-test · UI 1.2.0-dev-test (bundled)";
            assert!(
                elements
                    .iter()
                    .any(|n| n.text.as_deref() == Some(expected_pill)),
                "version pill must display /api/meta versions at {w}x{h}; texts={:?}",
                elements
                    .iter()
                    .filter_map(|n| n.text.as_deref())
                    .filter(|txt| txt.contains("1.2.0") || txt.contains("UI"))
                    .collect::<Vec<_>>()
            );

            // 20 recents scroll inside launcher-recent-card without moving the footer pill.
            let count = find_el("launcher-recent-card-count");
            assert_eq!(count.text.as_deref(), Some("20 items"));
            let card = find_el("launcher-recent-card");
            let first_key = recent::recent_row_key("/Users/alice/work/project-00");
            let first_y_before = find_el(&first_key).rect[1];
            let cx = card.rect[0] + card.rect[2] * 0.5;
            let cy = card.rect[1] + card.rect[3] * 0.5;
            rt.wheel(cx, cy, -240.0);
            rt.frame(0.02);
            let elements_after = rt.elements();
            let first_y_after = elements_after
                .iter()
                .find(|n| n.key.as_deref() == Some(first_key.as_str()))
                .expect("first recent row after scroll")
                .rect[1];
            let pill_y_after = elements_after
                .iter()
                .find(|n| n.key.as_deref() == Some("launcher-version-pill"))
                .expect("version pill after scroll")
                .rect[1];
            assert!(
                first_y_after < first_y_before - 10.0,
                "recent list must scroll inside its card at {w}x{h}: before={first_y_before} after={first_y_after}"
            );
            assert!(
                (pill_y_after - pill_y_before).abs() <= 0.5,
                "version pill must stay pinned while recent list scrolls at {w}x{h}: before={pill_y_before} after={pill_y_after}"
            );
        }
    });
}
