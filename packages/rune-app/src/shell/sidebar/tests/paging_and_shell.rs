use super::{click, find_node, ready_project_state, settle};
use crate::{Phase, State, strings, workspace};
use rune::rune_json::Value;
use rune::{Cx, Env, Runtime};
#[test]
fn header_favorites_and_clearable_badges() {
    let mut s = ready_project_state();
    s.phase = Phase::Streaming;
    if let Some(a) = s.agent.as_mut() {
        a.online = true;
        a.running = true;
    }
    crate::shell::session_actions::seed_favorites_for_test(&mut s, &["second"]);
    workspace::fixture_session_marker(&mut s, "second", None, workspace::SessionRowStatus::Idle);

    let full_english =
        |s: &State, cx: &mut Cx<State>| strings::with_locale("en", || crate::view(s, cx));
    let mut rt = Runtime::new(s, full_english, (1280.0, 800.0), Env::new(false, 1.0));
    rt.on_key =
        Some(|s, event, tx| strings::with_locale("en", || crate::shell::keys(s, event, tx)));
    settle(&mut rt);

    // center header status badge visible while streaming.
    assert!(
        rt.find("session-header-status").is_some(),
        "header status pill must render while session is working"
    );

    // header mounts Solid controls without the non-Solid pencil rename trigger.
    assert!(
        rt.find("tab-rename-trigger").is_none(),
        "non-Solid pencil rename trigger must not appear in session-header"
    );
    for key in [
        "command-palette-toggle",
        "transcript-filters-trigger",
        "connection-status",
    ] {
        assert!(rt.find(key).is_some(), "session-header must mount {key}");
    }

    // favorited session sorts first in both displayed rows and shortcut order (`visible_session_ids`),
    // and renders the pinned blue star on inactive favorite rows.
    assert_eq!(
        crate::shell::sidebar::visible_session_ids(&rt.state),
        vec!["second".to_string(), "session".to_string()],
        "favorite row must sort first for both display and Ctrl+1..9 shortcuts"
    );
    assert!(
        rt.find("session-favorite-pin-second").is_some(),
        "inactive favorite row must render always-visible blue star indicator"
    );

    // Idle pill is clearable on click; Interrupted pill is also clearable on click.
    assert!(
        rt.find("session-status-second").is_some(),
        "Idle pill must render on second session row"
    );
    click(&mut rt, "session-status-second");
    settle(&mut rt);
    assert!(
        rt.find("session-status-second").is_none(),
        "clicking clearable Idle pill must clear it"
    );

    rt.update(|s, tx| {
        workspace::fixture_session_marker(
            s,
            "second",
            None,
            workspace::SessionRowStatus::Interrupted,
        );
        tx.instant();
    });
    settle(&mut rt);
    assert!(
        rt.find("session-status-second").is_some(),
        "Interrupted pill must render"
    );
    click(&mut rt, "session-status-second");
    settle(&mut rt);
    assert!(
        rt.find("session-status-second").is_none(),
        "clicking clearable Interrupted pill must clear it"
    );
}

#[test]
fn subsession_tree_and_continuous_paging() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };
    use std::thread;
    use std::time::{Duration, Instant};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = format!("http://{}", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = stop.clone();
    let page2_hits = Arc::new(AtomicUsize::new(0));
    let page2_hits_srv = page2_hits.clone();

    let worker = thread::spawn(move || {
        while !stop_srv.load(Ordering::Relaxed) {
            let mut stream = match listener.accept() {
                Ok((s, _)) => s,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(2));
                    continue;
                }
                Err(_) => break,
            };
            let _ = stream.set_nonblocking(false);
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let head = String::from_utf8_lossy(&buf[..n]);
            let req_line = head.lines().next().unwrap_or("");
            let payload = if req_line.contains("/session-favorites") {
                serde_json::to_vec(&serde_json::json!({
                    "source": "srv",
                    "revision": 1,
                    "records": {}
                }))
                .unwrap()
            } else if req_line.contains("/worktrees") {
                serde_json::to_vec(&serde_json::json!({ "worktrees": [] })).unwrap()
            } else if req_line.contains("cursor=page2") {
                // Also test cursor cycle guard: returning cursor "page2" again must halt cleanly.
                page2_hits_srv.fetch_add(1, Ordering::Relaxed);
                serde_json::to_vec(&serde_json::json!({
                    "data": [
                        {
                            "id": "root-2",
                            "title": "Second Root",
                            "parentID": null,
                            "location": { "directory": "/repo" },
                            "time": { "created": 100, "updated": 100 }
                        },
                        {
                            "id": "child-1b",
                            "title": "Child Idle",
                            "parentID": "parent-1",
                            "location": { "directory": "/repo" },
                            "time": { "created": 200, "updated": 200 }
                        }
                    ],
                    "cursor": { "next": "page2" }
                }))
                .unwrap()
            } else {
                serde_json::to_vec(&serde_json::json!({
                    "data": [
                        {
                            "id": "parent-1",
                            "title": "Parent Mission",
                            "parentID": null,
                            "location": { "directory": "/repo" },
                            "time": { "created": 300, "updated": 300 }
                        },
                        {
                            "id": "child-1a",
                            "title": "Child Working",
                            "parentID": "parent-1",
                            "location": { "directory": "/repo" },
                            "time": { "created": 250, "updated": 250 }
                        }
                    ],
                    "cursor": { "next": "page2" }
                }))
                .unwrap()
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                payload.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.write_all(&payload);
        }
    });

    let mut s = ready_project_state();
    let backend = crate::backend::Backend::unauthenticated(&addr).unwrap();
    if let Some(l) = s.screen.launcher_mut() {
        l.connection = Some(backend);
        l.sessions.clear();
    }
    workspace::fixture_session_marker(
        &mut s,
        "child-1a",
        Some("parent-1"),
        workspace::SessionRowStatus::Working,
    );
    workspace::fixture_session_marker(
        &mut s,
        "child-1b",
        Some("parent-1"),
        workspace::SessionRowStatus::Idle,
    );

    let full_english =
        |s: &State, cx: &mut Cx<State>| strings::with_locale("en", || crate::view(s, cx));
    let mut rt = Runtime::new(s, full_english, (1280.0, 800.0), Env::new(false, 1.0));
    rt.on_key =
        Some(|s, event, tx| strings::with_locale("en", || crate::shell::keys(s, event, tx)));
    rt.update(|s, _| crate::launcher::list(s, false));

    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        rt.update(|s, tx| {
            let _ = crate::launcher::poll(s, tx);
            let _ = crate::shell::session_actions::poll(s, tx);
        });
        settle(&mut rt);
        if rt.find("session-row-root-2").is_some()
            && !crate::shell::session_actions::is_auto_paging(&rt.state)
        {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }

    // page 2 loaded continuously in background without locking `l.pending`,
    // no manual "more-sessions" gate, and repeating cursor halted after 1 fetch.
    assert!(
        rt.state.screen.launcher().is_some_and(|l| !l.pending),
        "background auto-paging must never leave launcher pending/locked"
    );
    assert!(
        rt.find("session-row-parent-1").is_some() && rt.find("session-row-root-2").is_some(),
        "continuous paging must load both page 1 and page 2 roots"
    );
    assert!(
        rt.find("more-sessions").is_none(),
        "manual more-sessions button must not be rendered"
    );
    assert_eq!(
        page2_hits.load(Ordering::Relaxed),
        1,
        "cursor cycle guard must halt after observing a repeated cursor once"
    );

    // parent shows collapsible expander with descendant activity summary.
    assert!(
        rt.find("session-expand-parent-1").is_some(),
        "parent with sub-sessions must show chevron expander"
    );
    assert!(
        rt.find("session-child-1a").is_none(),
        "sub-sessions stay collapsed until expanded"
    );
    let tree_collapsed = rt.accessibility_json().to_string();
    assert!(
        tree_collapsed.contains("1 subsession working, 1 subsession idle"),
        "expander must announce child activity counts: {tree_collapsed}"
    );

    // Expand parent and verify sub-sessions appear in both UI and `visible_session_ids` order.
    click(&mut rt, "session-expand-parent-1");
    settle(&mut rt);
    assert!(
        rt.find("session-child-1a").is_some() && rt.find("session-child-1b").is_some(),
        "expanding parent must mount sub-session rows"
    );
    assert_eq!(
        crate::shell::sidebar::visible_session_ids(&rt.state),
        vec![
            "parent-1".to_string(),
            "child-1a".to_string(),
            "child-1b".to_string(),
            "root-2".to_string(),
        ],
        "expanded sub-sessions must match visible_session_ids order"
    );

    // Collapse again.
    click(&mut rt, "session-expand-parent-1");
    settle(&mut rt);
    assert!(
        rt.find("session-child-1a").is_none(),
        "clicking chevron again must collapse sub-sessions"
    );

    stop.store(true, Ordering::Relaxed);
    let _ = worker.join();
}

#[test]
fn windows_menus_and_temporary_tab_strip() {
    let mut s = ready_project_state();
    s.workspace = Some(workspace::Ui::new());
    workspace::connected(&mut s);
    let full_english =
        |s: &State, cx: &mut Cx<State>| strings::with_locale("en", || crate::view(s, cx));
    let mut rt = Runtime::new(s, full_english, (1280.0, 800.0), Env::new(false, 1.0));
    rt.update(|s, tx| {
        workspace::opened(
            s,
            &crate::catalog::Project {
                id: "main-proj".into(),
                path: "/repo/CodeNomad".into(),
                temporary: false,
            },
        );
        workspace::new_tab(s, tx);
        let temp_proj = crate::catalog::Project {
            id: "temp-proj".into(),
            path: "/tmp/codenomad-temp-2026-11-28".into(),
            temporary: true,
        };
        workspace::opened(s, &temp_proj);
        if let Some(l) = s.screen.launcher_mut() {
            l.project = Some(temp_proj);
        }
    });
    settle(&mut rt);

    // on Windows and Linux native desktop, exact 5 Solid menus without redundant app-title text,
    // and Edit menu preserves composer focus, enables Cut/Copy/Paste/Select All, and never
    // mutates composer draft when another input outside the composer is focused.
    if cfg!(any(target_os = "windows", target_os = "linux")) {
        assert!(
            rt.find("app-title").is_none(),
            "Windows and Linux menu bar must omit redundant app-title text before menus"
        );
        for key in [
            "window.menu.file",
            "window.menu.edit",
            "window.menu.view",
            "window.menu.window",
            "window.menu.help",
        ] {
            assert!(rt.find(key).is_some(), "Windows menu bar must expose {key}");
        }

        // Switch to chat view so the composer is mounted, focus it, select "hello", and
        // click Edit: preserve_focus_on_press keeps focus in the composer so Cut/Copy/Paste/
        // Select All are enabled and Cut removes "hello".
        rt.update(|s, _| s.show_chat());
        settle(&mut rt);
        assert!(
            rt.find("composer").is_some(),
            "test requires composer to be mounted"
        );
        rt.update(|s, tx| {
            s.draft = rune::edit::TextEdit::new("hello world");
            s.draft.set_selection(0, 5);
            tx.focus("composer", false);
        });
        settle(&mut rt);
        let before_edit = rt
            .elements()
            .into_iter()
            .filter(|el| el.focused || el.path.contains("/composer"))
            .map(|el| (el.path, el.role, el.focusable, el.focused, el.inert))
            .collect::<Vec<_>>();
        let is_disabled = |item: &Value| {
            item["states"]
                .as_array()
                .is_some_and(|states| states.iter().any(|s| s == "disabled"))
        };
        click(&mut rt, "window.menu.edit");
        assert!(
            rt.popup_menu().is_none(),
            "Windows titlebar menu must render in-window without Win32 TrackPopupMenu"
        );
        let edit_tree = rt.accessibility_json();
        assert!(
            find_node(&edit_tree, "titlebar-menu-popover").is_some(),
            "in-window Edit menu popover must open"
        );
        for id in [
            "titlebar-menu-cut",
            "titlebar-menu-copy",
            "titlebar-menu-paste",
            "titlebar-menu-select-all",
        ] {
            let item = find_node(&edit_tree, id).unwrap_or_else(|| panic!("missing {id}"));
            assert!(
                !is_disabled(item),
                "Edit {id} must be enabled when composer text is selected: {item}; focus={before_edit:?}"
            );
        }
        click(&mut rt, "titlebar-menu-cut");
        assert_eq!(
            rt.state.draft.text, " world",
            "Edit Cut must remove selected composer text via TextEdit"
        );

        // Sidebar search and the composer both key their text input "input".
        click(&mut rt, "session-search-toggle");
        settle(&mut rt);
        rt.update(|s, tx| {
            s.draft.set_selection(0, s.draft.text.len());
            tx.focus("session-search", false);
        });
        settle(&mut rt);
        click(&mut rt, "window.menu.edit");
        let other_tree = rt.accessibility_json();
        assert!(
            find_node(&other_tree, "titlebar-menu-popover").is_some(),
            "in-window Edit menu popover must open outside composer"
        );
        for id in [
            "titlebar-menu-cut",
            "titlebar-menu-copy",
            "titlebar-menu-paste",
            "titlebar-menu-select-all",
        ] {
            let item = find_node(&other_tree, id).unwrap_or_else(|| panic!("missing {id}"));
            assert!(
                !is_disabled(item),
                "Edit {id} must be enabled when search is focused: {item}"
            );
        }
        rt.key(rune::KeyEvent {
            key: rune::Key::Escape,
            mods: rune::Mods::default(),
        });
        settle(&mut rt);
        assert!(
            rt.find("titlebar-menu-popover").is_none(),
            "Escape must close the in-window Edit menu"
        );
        assert_eq!(
            rt.state.draft.text, " world",
            "Edit menu outside composer must not mutate composer draft"
        );
    }

    // temporary workspace tab displays Temporary label (with hourglass icon in theme).
    let tree = rt.accessibility_json().to_string();
    assert!(
        tree.contains("Temporary"),
        "temporary workspace tab must display localized Temporary label: {tree}"
    );
}

#[test]
fn page_error_retry_and_refresh_reset() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };
    use std::thread;
    use std::time::{Duration, Instant};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = format!("http://{}", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = stop.clone();
    let fail_page2 = Arc::new(AtomicBool::new(true));
    let fail_page2_srv = fail_page2.clone();
    let page2_hits = Arc::new(AtomicUsize::new(0));
    let page2_hits_srv = page2_hits.clone();

    let worker = thread::spawn(move || {
        while !stop_srv.load(Ordering::Relaxed) {
            let mut stream = match listener.accept() {
                Ok((s, _)) => s,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(2));
                    continue;
                }
                Err(_) => break,
            };
            let _ = stream.set_nonblocking(false);
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let head = String::from_utf8_lossy(&buf[..n]);
            let req_line = head.lines().next().unwrap_or("");
            let (status, payload) = if req_line.contains("/session-favorites") {
                (
                    "200 OK",
                    serde_json::to_vec(&serde_json::json!({
                        "source": "srv",
                        "revision": 1,
                        "records": {}
                    }))
                    .unwrap(),
                )
            } else if req_line.contains("/worktrees") {
                (
                    "200 OK",
                    serde_json::to_vec(&serde_json::json!({ "worktrees": [] })).unwrap(),
                )
            } else if req_line.contains("cursor=page2") {
                page2_hits_srv.fetch_add(1, Ordering::Relaxed);
                if fail_page2_srv.load(Ordering::Relaxed) {
                    ("500 Internal Server Error", b"{}".to_vec())
                } else {
                    (
                        "200 OK",
                        serde_json::to_vec(&serde_json::json!({
                            "data": [
                                {
                                    "id": "root-2",
                                    "title": "Recovered Page 2",
                                    "parentID": null,
                                    "location": { "directory": "/repo" },
                                    "time": { "created": 100, "updated": 100 }
                                }
                            ],
                            "cursor": { "next": null }
                        }))
                        .unwrap(),
                    )
                }
            } else {
                (
                    "200 OK",
                    serde_json::to_vec(&serde_json::json!({
                        "data": [
                            {
                                "id": "root-1",
                                "title": "Page 1 Root",
                                "parentID": null,
                                "location": { "directory": "/repo" },
                                "time": { "created": 300, "updated": 300 }
                            }
                        ],
                        "cursor": { "next": "page2" }
                    }))
                    .unwrap(),
                )
            };
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                payload.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.write_all(&payload);
        }
    });

    let mut s = ready_project_state();
    let backend = crate::backend::Backend::unauthenticated(&addr).unwrap();
    if let Some(l) = s.screen.launcher_mut() {
        l.connection = Some(backend);
        l.sessions.clear();
    }
    let full_english =
        |s: &State, cx: &mut Cx<State>| strings::with_locale("en", || crate::view(s, cx));
    let mut rt = Runtime::new(s, full_english, (1280.0, 800.0), Env::new(false, 1.0));
    rt.update(|s, _| crate::launcher::list(s, false));

    // 1. Page 2 fails with 500: page 1 stays intact, error + Retry appear, no spin loop.
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        rt.update(|s, tx| {
            let _ = crate::launcher::poll(s, tx);
            let _ = crate::shell::session_actions::poll(s, tx);
        });
        settle(&mut rt);
        if rt
            .state
            .screen
            .launcher()
            .is_some_and(|l| l.error.is_some())
        {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert!(
        rt.find("session-row-root-1").is_some(),
        "page 2 error must preserve already-loaded page 1 rows"
    );
    assert_eq!(
        rt.state.screen.launcher().and_then(|l| l.error),
        Some("rune.list_error"),
        "page 2 error must expose rune.list_error"
    );
    assert!(
        rt.find("refresh-sessions").is_some(),
        "page 2 error must expose Retry button"
    );
    assert_eq!(page2_hits.load(Ordering::Relaxed), 1);

    // 2. Recover page 2 and click Retry: listing_epoch resets halt/seen_cursors and loads page 2.
    fail_page2.store(false, Ordering::Relaxed);
    click(&mut rt, "refresh-sessions");
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        rt.update(|s, tx| {
            let _ = crate::launcher::poll(s, tx);
            let _ = crate::shell::session_actions::poll(s, tx);
        });
        settle(&mut rt);
        if rt.find("session-row-root-2").is_some()
            && !crate::shell::session_actions::is_auto_paging(&rt.state)
        {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert!(
        rt.find("session-row-root-1").is_some() && rt.find("session-row-root-2").is_some(),
        "Retry after page 2 error must recover both pages"
    );
    assert_eq!(rt.state.screen.launcher().and_then(|l| l.error), None);
    assert_eq!(page2_hits.load(Ordering::Relaxed), 2);

    // 3. Explicit page-1 refresh after paging must reset seen_cursors and load page 2 again.
    rt.update(|s, _| crate::launcher::list(s, false));
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        rt.update(|s, tx| {
            let _ = crate::launcher::poll(s, tx);
            let _ = crate::shell::session_actions::poll(s, tx);
        });
        settle(&mut rt);
        if page2_hits.load(Ordering::Relaxed) >= 3
            && rt.find("session-row-root-2").is_some()
            && !crate::shell::session_actions::is_auto_paging(&rt.state)
        {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert!(
        rt.find("session-row-root-1").is_some() && rt.find("session-row-root-2").is_some(),
        "refresh must not falsely trigger cursor cycle guard on page 2"
    );
    assert_eq!(page2_hits.load(Ordering::Relaxed), 3);

    stop.store(true, Ordering::Relaxed);
    let _ = worker.join();
}
