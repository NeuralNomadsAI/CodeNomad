//! Parity tests for Domaine 1 (SH-P95-2): A5, A6, A10, A14, A16, A17, Clone & Disconnected modal.
use crate::{
    State,
    backend::Backend,
    catalog::Project,
    launcher::{self, clone, disconnected, recent},
    platform, settings, shell, strings, workspace,
};
use codenomad_client::bounded;
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use rune_theme_codenomad::launcher::dialogs;
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..8 {
        rt.update(|s, tx| {
            let _ = shell::poll(s, tx);
            let _ = launcher::poll(s, tx);
        });
        rt.frame(1.0 / 60.0);
    }
}

fn click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing key: {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

fn send_key(rt: &mut Runtime<State>, key: Key, mods: Mods) {
    let event = KeyEvent { key, mods };
    rt.key(event.clone());
    settle(rt);
    rt.key_up(event);
}

fn base_home_state() -> State {
    let mut s = crate::init();
    s.screen = crate::screen::Screen::Launcher(Box::new(launcher::Launcher::fixture()));
    let mut ui = workspace::Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let alpha = Project {
        id: "p-alpha".into(),
        path: "/Users/alice/work/alpha".into(),
        temporary: false,
    };
    if let Some(l) = s.screen.launcher_mut() {
        l.connection = Some(backend);
        l.server_id = Some("srv-parity".into());
        l.projects = vec![alpha.clone()];
        l.project = Some(alpha.clone());
    }
    workspace::opened(&mut s, &alpha);
    let mut rt = Runtime::new(s, crate::view, (1280.0, 800.0), Env::new(false, 1.0));
    rt.update(workspace::new_tab);
    rt.state
}

#[test]
fn recent_menu_a17_keeps_long_french_label_on_one_line_with_bottom_padding() {
    strings::with_locale("fr", || {
        for (w, h) in [(1280.0, 800.0), (411.0, 914.0)] {
            let mut s = base_home_state();
            settings::fixture_state(
                &mut s,
                serde_json::json!({
                    "locale": "fr",
                    "recentFolders": [
                        { "path": "/Users/alice/work/alpha", "lastAccessed": 5000 }
                    ]
                }),
            );
            let mut rt = Runtime::new(s, crate::view, (w, h), Env::new(false, 1.0));
            rt.frame(0.0);
            rt.frame(0.02);

            let menu_key = recent::path_menu_key("/Users/alice/work/alpha");
            let trigger_key = format!("{menu_key}:trigger");
            click(&mut rt, &trigger_key);

            let elements = rt.elements();
            let find_el = |key: &str| {
                elements
                    .iter()
                    .find(|n| n.key.as_deref() == Some(key))
                    .unwrap_or_else(|| panic!("missing element {key} at {w}x{h}"))
            };
            let menu = find_el(&format!("{menu_key}:menu"));
            let rename = find_el(&format!("{menu_key}:item:rename"));
            let remove = find_el(&format!("{menu_key}:item:remove"));

            assert!(
                menu.rect[2] >= 260.0 && menu.rect[0] + menu.rect[2] <= w + 1.0,
                "recent menu must fit viewport and be wide enough for French labels at {w}x{h}: menu={:?}",
                menu.rect
            );
            assert!(
                rename.rect[3] <= 44.0,
                "\"Renommer l'espace de travail\" must fit on one line without wrapping at {w}x{h}: rename={:?}",
                rename.rect
            );
            let bottom_gap = (menu.rect[1] + menu.rect[3]) - (remove.rect[1] + remove.rect[3]);
            assert!(
                bottom_gap >= 5.0,
                "last menu item must keep symmetric bottom padding above menu border at {w}x{h}: gap={bottom_gap} menu={:?} remove={:?}",
                menu.rect,
                remove.rect
            );
        }
    });
}

#[test]
fn recents_a10_a14_a16_deduplicate_open_elsewhere_inline_badge_and_temporary_name() {
    strings::with_locale("fr", || {
        let mut s = base_home_state();
        let alpha = Project {
            id: "p-alpha".into(),
            path: "/Users/alice/work/alpha".into(),
            temporary: false,
        };
        let beta_one = Project {
            id: "p-beta-1".into(),
            path: "/Users/alice/work/beta".into(),
            temporary: false,
        };
        let beta_two = Project {
            id: "p-beta-2".into(),
            path: "/Users/alice/work/beta/".into(),
            temporary: false,
        };
        let unregistered = Project {
            id: "p-synthetic".into(),
            path: "/srv/unregistered/synthetic".into(),
            temporary: false,
        };
        let temp_proj = Project {
            id: "p-temp".into(),
            path: "/Users/alice/.config/codenomad/temporary-workspaces/20261121-195300-abcd".into(),
            temporary: true,
        };
        if let Some(l) = s.screen.launcher_mut() {
            l.projects = vec![alpha, beta_one, beta_two, unregistered, temp_proj];
        }
        settings::fixture_state(
            &mut s,
            serde_json::json!({
                "locale": "fr",
                "recentFolders": [
                    { "path": "/Users/alice/work/alpha", "lastAccessed": 9000 },
                    { "path": "/Users/alice/work/beta", "lastAccessed": 8000 },
                    { "path": "/Users/alice/work/beta/", "lastAccessed": 7000 },
                    { "path": "/Users/alice/.config/codenomad/temporary-workspaces/20261121-195300-abcd", "lastAccessed": 1_763_754_780_000u64 }
                ]
            }),
        );

        let entries = recent::collect_recent_entries(&s);
        // A14: unregistered server project ("synthetic") must NOT appear in recents.
        // A16: duplicate "beta" entries / server instances must collapse into one row.
        assert_eq!(entries.len(), 3, "entries={entries:?}");
        assert!(
            !entries.iter().any(|e| e.path.contains("synthetic")),
            "unregistered server project must not pollute recents"
        );

        let alpha_entry = entries.iter().find(|e| e.path.ends_with("/alpha")).unwrap();
        assert!(alpha_entry.open_tab_key.is_some());
        assert!(!alpha_entry.open_elsewhere);

        let beta_entry = entries.iter().find(|e| e.path.ends_with("/beta")).unwrap();
        assert!(beta_entry.open_tab_key.is_none());
        assert!(
            beta_entry.open_elsewhere,
            "beta open on server outside current window must be marked open_elsewhere"
        );

        let temp_entry = entries.iter().find(|e| e.temporary).unwrap();
        assert!(
            temp_entry.display_name.starts_with("Temporaire"),
            "unnamed temporary recent must format as Temporaire · <date>, got {:?}",
            temp_entry.display_name
        );
        assert!(
            !temp_entry.display_name.contains("20261121-195300"),
            "temporary recent must not leak raw directory slug: {:?}",
            temp_entry.display_name
        );

        let mut rt = Runtime::new(s, crate::view, (1280.0, 800.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.frame(0.02);
        let elements = rt.elements();
        let find_el = |key: &str| {
            elements
                .iter()
                .find(|n| n.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing element {key}"))
        };

        // A10: OUVERT badge renders inline on line 1 right after project name for current-window tab only.
        let alpha_name = find_el("project-p-alpha-name");
        let alpha_badge = find_el(&recent::open_badge_key("/Users/alice/work/alpha"));
        assert!(
            (alpha_badge.rect[1] - alpha_name.rect[1]).abs() <= 8.0,
            "OUVERT badge must sit inline on line 1: name={:?} badge={:?}",
            alpha_name.rect,
            alpha_badge.rect
        );
        assert!(
            alpha_badge.rect[0] >= alpha_name.rect[0] + alpha_name.rect[2] - 1.0,
            "OUVERT badge must follow project name in LTR: name={:?} badge={:?}",
            alpha_name.rect,
            alpha_badge.rect
        );
        let alpha_trigger = find_el(&format!(
            "{}:trigger",
            recent::path_menu_key("/Users/alice/work/alpha")
        ));
        assert!(
            alpha_badge.rect[0] + alpha_badge.rect[2] < alpha_trigger.rect[0] - 20.0,
            "OUVERT badge must sit inline next to name, not pinned against the overflow trigger: badge={:?} trigger={:?}",
            alpha_badge.rect,
            alpha_trigger.rect
        );

        // Beta is open elsewhere -> NO OUVERT badge, YES green status dot + description.
        assert!(
            rt.find(&recent::open_badge_key("/Users/alice/work/beta"))
                .is_none()
        );
        assert!(
            elements
                .iter()
                .any(|n| n.key.as_deref() == Some("project-p-beta-1-open-elsewhere")),
            "beta must render green open-elsewhere status dot"
        );
        let beta_row = find_el("project-p-beta-1");
        assert_eq!(
            beta_row.description.as_deref(),
            Some(strings::t("folderSelection.recent.openElsewhere"))
        );
    });
}

#[test]
fn clone_a6_top_bar_actions_and_clone_dialog_submit_error_and_capability_gating() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let fail_next = Arc::new(AtomicBool::new(true));
    let recorded_clones: Arc<Mutex<Vec<serde_json::Value>>> = Arc::new(Mutex::new(Vec::new()));

    let stop_srv = stop.clone();
    let fail_srv = fail_next.clone();
    let clones_srv = recorded_clones.clone();
    let server = thread::spawn(move || {
        while !stop_srv.load(Ordering::SeqCst) {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            if stop_srv.load(Ordering::SeqCst) {
                break;
            }
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let mut header_end = None;
            let mut content_len = 0usize;
            while let Ok(n) = stream.read(&mut chunk) {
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
            let req_line = String::from_utf8_lossy(&buf[..end])
                .lines()
                .next()
                .unwrap_or("")
                .to_owned();
            let body_bytes = &buf[end..buf.len().min(end + content_len)];
            let (status, payload) = if req_line.starts_with("GET /api/meta") {
                (
                    "200 OK",
                    r#"{"serverId":"srv-clone","apiContract":1,"capabilities":["workspaces","temporary-workspaces","workspace-clone"]}"#.to_owned(),
                )
            } else if req_line.starts_with("POST /api/workspaces/clone") {
                let parsed: serde_json::Value =
                    serde_json::from_slice(body_bytes).unwrap_or(serde_json::Value::Null);
                clones_srv.lock().unwrap().push(parsed.clone());
                if fail_srv.swap(false, Ordering::SeqCst) {
                    (
                        "409 Conflict",
                        r#"{"error":"Destination already exists"}"#.to_owned(),
                    )
                } else {
                    let path = parsed["destinationPath"]
                        .as_str()
                        .unwrap_or("/Users/alice/work/demo");
                    (
                        "201 Created",
                        serde_json::json!({ "path": path }).to_string(),
                    )
                }
            } else {
                ("200 OK", "[]".to_owned())
            };
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });

    let backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
    let attest = backend.clone();
    let (done_tx, done_rx) = bounded(1);
    platform::spawn(async move {
        let _ = done_tx.try_send(attest.attest_server().await.is_ok());
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(ok) = done_rx.try_recv() {
            assert!(ok, "attest_server failed");
            break;
        }
        assert!(Instant::now() < deadline, "attest_server timeout");
        thread::sleep(Duration::from_millis(5));
    }

    strings::with_locale("fr", || {
        let mut s = base_home_state();
        s.screen.launcher_mut().unwrap().connection = Some(backend.clone());
        settings::fixture_state(
            &mut s,
            serde_json::json!({
                "locale": "fr",
                "recentFolders": [
                    { "path": "/Users/alice/work/alpha", "lastAccessed": 5000 }
                ]
            }),
        );
        let mut rt = Runtime::new(s, crate::view, (1280.0, 800.0), Env::new(false, 1.0));
        rt.on_key = Some(|s, event, tx| strings::with_locale("fr", || shell::keys(s, event, tx)));
        settle(&mut rt);

        // Both top actions mount: Temporary (left) and Clone (right).
        let temp_pos = rt.find("new-temporary-tab").expect("new-temporary-tab");
        let clone_pos = rt.find(clone::CLONE_BUTTON_KEY).expect("clone-repository");
        assert!(
            temp_pos.0 < clone_pos.0,
            "temporary button must sit on left and clone button on right: temp={temp_pos:?} clone={clone_pos:?}"
        );

        // Open Clone dialog.
        click(&mut rt, clone::CLONE_BUTTON_KEY);
        assert!(clone::is_open(&rt.state));
        assert!(rt.find(dialogs::CLONE_DIALOG).is_some());

        // Empty submit shows inline required error.
        click(&mut rt, dialogs::CLONE_SUBMIT_BUTTON);
        assert!(clone::is_open(&rt.state));
        assert!(rt.elements().iter().any(|n| n.role == "alert"
            && n.text.as_deref()
                == Some(strings::t("folderSelection.clone.dialog.errorRequired"))));

        // Type repository URL -> destination auto-suggests `/Users/alice/work/demo`.
        rt.update(|s, tx| {
            clone::set_repository_url_for_test(s, "https://github.com/org/demo.git");
            tx.instant();
        });
        settle(&mut rt);

        // Toggle cleanup checkbox.
        click(&mut rt, dialogs::CLONE_CLEANUP_CHECKBOX);

        // First submit returns 409 -> dialog stays open with server error message.
        click(&mut rt, dialogs::CLONE_SUBMIT_BUTTON);
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            settle(&mut rt);
            if rt.elements().iter().any(|n| {
                n.role == "alert" && n.text.as_deref() == Some("Destination already exists")
            }) {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(clone::is_open(&rt.state));
        assert!(
            rt.elements()
                .iter()
                .any(|n| n.role == "alert"
                    && n.text.as_deref() == Some("Destination already exists")),
            "server error must render inline in clone dialog"
        );

        // Verify clone request overrides default 30 s HTTP timeout for long git clones.
        assert!(
            clone::CLONE_REQUEST_TIMEOUT > codenomad_client::http::REQUEST_TIMEOUT,
            "clone timeout must exceed default REQUEST_TIMEOUT"
        );

        // Second submit succeeds (201) -> closes dialog and sends expected JSON payload.
        click(&mut rt, dialogs::CLONE_SUBMIT_BUTTON);
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline && clone::is_open(&rt.state) {
            settle(&mut rt);
            thread::sleep(Duration::from_millis(10));
        }
        assert!(!clone::is_open(&rt.state), "clone dialog must close on 201");
        let calls = recorded_clones.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[1]["repositoryUrl"], "https://github.com/org/demo.git");
        assert_eq!(calls[1]["destinationPath"], "/Users/alice/work/demo");
        assert_eq!(calls[1]["cleanup"], true);
    });

    stop.store(true, Ordering::SeqCst);
    let _ = std::net::TcpStream::connect(addr);
    let _ = server.join();
}

#[test]
fn disconnected_modal_shows_details_blocks_escape_and_closes_instance_tab() {
    strings::with_locale("fr", || {
        let s = base_home_state();
        let mut rt = Runtime::new(s, crate::view, (1280.0, 800.0), Env::new(false, 1.0));
        rt.on_key = Some(|s, event, tx| strings::with_locale("fr", || shell::keys(s, event, tx)));
        // Switch from New tab back to the open alpha workspace tab.
        rt.update(|s, tx| {
            let tab_key = workspace::open_tab_for_folder(s, "/Users/alice/work/alpha").unwrap();
            workspace::select(s, &tab_key, tx);
        });
        settle(&mut rt);
        let before_tabs = rt.state.workspace.as_ref().unwrap().tab_count();
        assert_eq!(before_tabs, 2);

        // Show Instance Disconnected modal for the active workspace.
        rt.update(|s, tx| {
            let tab_key = workspace::open_tab_for_folder(s, "/Users/alice/work/alpha");
            disconnected::show(
                s,
                "p-alpha".into(),
                tab_key,
                Some("/Users/alice/work/alpha".into()),
                Some("Process exited with code 1".into()),
                tx,
            );
        });
        settle(&mut rt);

        assert!(disconnected::is_open(&rt.state));
        assert!(rt.find(dialogs::DISCONNECTED_DIALOG).is_some());
        let texts: Vec<_> = rt.elements().into_iter().filter_map(|n| n.text).collect();
        assert!(texts.iter().any(|t| t == "Instance déconnectée"));
        assert!(texts.iter().any(|t| t == "Process exited with code 1"));
        assert!(texts.iter().any(|t| t == "/Users/alice/work/alpha"));
        assert!(texts.iter().any(|t| t == "Fermer l'instance"));

        // Modal must survive input_scope renewal (e.g. show_chat/activate transitions).
        rt.update(|s, _| {
            s.renew_scope();
        });
        settle(&mut rt);
        assert!(
            disconnected::is_open(&rt.state),
            "disconnected modal must stay visible across input_scope renewals"
        );

        // Escape must NOT silently dismiss the disconnected modal.
        send_key(&mut rt, Key::Escape, Mods::default());
        assert!(disconnected::is_open(&rt.state));

        // Clicking "Fermer l'instance" dismisses the modal AND closes the dead workspace tab.
        click(&mut rt, dialogs::DISCONNECTED_CLOSE_BUTTON);
        assert!(!disconnected::is_open(&rt.state));
        assert!(
            workspace::open_tab_for_folder(&rt.state, "/Users/alice/work/alpha").is_none(),
            "closing disconnected instance must close its workspace tab"
        );
    });
}

#[test]
fn disconnected_modal_never_strands_user_when_close_is_busy_or_blocked() {
    strings::with_locale("fr", || {
        let mut s = base_home_state();
        settings::fixture_config(
            &mut s,
            "http://127.0.0.1:9/",
            serde_json::json!({ "locale": "fr" }),
        );
        settings::fixture_state(
            &mut s,
            serde_json::json!({
                "locale": "fr",
                "recentFolders": [
                    { "path": "/Users/alice/work/alpha", "lastAccessed": 5000 }
                ]
            }),
        );
        let mut rt = Runtime::new(s, crate::view, (1280.0, 800.0), Env::new(false, 1.0));
        rt.on_key = Some(|s, event, tx| strings::with_locale("fr", || shell::keys(s, event, tx)));
        rt.update(|s, tx| {
            let tab_key = workspace::open_tab_for_folder(s, "/Users/alice/work/alpha").unwrap();
            workspace::select(s, &tab_key, tx);
        });
        settle(&mut rt);
        rt.update(|s, tx| {
            let tab_key = workspace::open_tab_for_folder(s, "/Users/alice/work/alpha");
            // Simulate a transient busy launcher so close_ordinary returns early.
            if let Some(l) = s.screen.launcher_mut() {
                l.pending = true;
            }
            disconnected::show(
                s,
                "p-alpha".into(),
                tab_key,
                Some("/Users/alice/work/alpha".into()),
                None,
                tx,
            );
        });
        settle(&mut rt);
        assert!(disconnected::is_open(&rt.state));

        // Clicking "Fermer l'instance" must dismiss the modal immediately (never strand the user).
        click(&mut rt, dialogs::DISCONNECTED_CLOSE_BUTTON);
        assert!(
            !disconnected::is_open(&rt.state),
            "disconnected modal must dismiss even when close_ordinary is transiently busy"
        );
        // Tab is still open while busy, then closes once busy clears and poll runs.
        assert!(workspace::open_tab_for_folder(&rt.state, "/Users/alice/work/alpha").is_some());
        rt.update(|s, tx| {
            if let Some(l) = s.screen.launcher_mut() {
                l.pending = false;
            }
            disconnected::poll(s, tx);
        });
        settle(&mut rt);
        assert!(
            workspace::open_tab_for_folder(&rt.state, "/Users/alice/work/alpha").is_none(),
            "deferred disconnected tab close must complete once busy clears"
        );
    });
}

#[test]
fn clone_dialog_allows_escape_while_cloning_and_handles_non_ascii_urls() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use std::thread;
    use std::time::{Duration, Instant};

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind slow clone test server");
    let addr = listener.local_addr().unwrap();
    let release = Arc::new(AtomicBool::new(false));
    let stop = Arc::new(AtomicBool::new(false));
    let release_srv = release.clone();
    let stop_srv = stop.clone();
    let server = thread::spawn(move || {
        while !stop_srv.load(Ordering::SeqCst) {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            if stop_srv.load(Ordering::SeqCst) {
                break;
            }
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let first = req.lines().next().unwrap_or("");
            let (status, body) = if first.starts_with("GET /api/meta") {
                (
                    "200 OK",
                    r#"{"serverId":"srv-clone","apiContract":1,"capabilities":["workspaces","temporary-workspaces","workspace-clone"]}"#,
                )
            } else if first.starts_with("POST /api/workspaces/clone") {
                let wait_until = Instant::now() + Duration::from_secs(5);
                while !release_srv.load(Ordering::SeqCst) && Instant::now() < wait_until {
                    thread::sleep(Duration::from_millis(10));
                }
                ("409 Conflict", r#"{"error":"Clone rejected"}"#)
            } else {
                ("200 OK", "[]")
            };
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    let backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
    let attest = backend.clone();
    let (done_tx, done_rx) = bounded(1);
    platform::spawn(async move {
        let _ = done_tx.try_send(attest.attest_server().await.is_ok());
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(ok) = done_rx.try_recv() {
            assert!(ok, "attest_server failed");
            break;
        }
        assert!(Instant::now() < deadline, "attest_server timeout");
        thread::sleep(Duration::from_millis(5));
    }

    strings::with_locale("fr", || {
        let mut s = base_home_state();
        s.screen.launcher_mut().unwrap().connection = Some(backend.clone());
        settings::fixture_state(
            &mut s,
            serde_json::json!({
                "locale": "fr",
                "recentFolders": [
                    { "path": "/Users/alice/work/alpha", "lastAccessed": 5000 }
                ]
            }),
        );
        let mut rt = Runtime::new(s, crate::view, (1280.0, 800.0), Env::new(false, 1.0));
        rt.on_key = Some(|s, event, tx| strings::with_locale("fr", || shell::keys(s, event, tx)));
        settle(&mut rt);

        click(&mut rt, clone::CLONE_BUTTON_KEY);
        assert!(clone::is_open(&rt.state));

        // Accented URL must never panic and suggests the accented repository folder name.
        rt.update(|s, tx| {
            clone::set_repository_url_for_test(s, "https://host/org/dépôt");
            tx.instant();
        });
        settle(&mut rt);

        // Start in-flight clone, then press Escape: dialog hides without locking the window.
        click(&mut rt, dialogs::CLONE_SUBMIT_BUTTON);
        send_key(&mut rt, Key::Escape, Mods::default());
        assert!(
            !clone::is_open(&rt.state),
            "Escape must hide the clone dialog while a clone is running"
        );

        // Release server error response while dialog is hidden, then poll and reopen.
        release.store(true, Ordering::SeqCst);
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            settle(&mut rt);
            rt.update(|s, tx| {
                clone::open(s, tx);
            });
            settle(&mut rt);
            if rt
                .elements()
                .iter()
                .any(|n| n.role == "alert" && n.text.as_deref() == Some("Clone rejected"))
            {
                break;
            }
            send_key(&mut rt, Key::Escape, Mods::default());
            thread::sleep(Duration::from_millis(10));
        }
        assert!(
            rt.elements()
                .iter()
                .any(|n| n.role == "alert" && n.text.as_deref() == Some("Clone rejected")),
            "background clone error must be preserved when reopening the clone dialog"
        );
    });

    release.store(true, Ordering::SeqCst);
    stop.store(true, Ordering::SeqCst);
    let _ = std::net::TcpStream::connect(addr);
    let _ = server.join();
}

#[test]
fn codenomad_rs_meta_workspace_clone_enables_clone_repository_button() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind codenomad-rs meta server");
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = stop.clone();
    let server = thread::spawn(move || {
        while !stop_srv.load(Ordering::SeqCst) {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            if stop_srv.load(Ordering::SeqCst) {
                break;
            }
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let first = req.lines().next().unwrap_or("");
            // Mirror `packages/server-rs/src/meta.rs::document` capabilities (without temporary-workspaces).
            let payload = if first.starts_with("GET /api/meta") {
                r#"{"serverId":"srv-rs-wave1","apiContract":1,"capabilities":["workspaces","events","workspace-files","workspace-git","linked-worktrees","workspace-clone","history-search","background-shells","config-files","previews","sidecars","service-usage","provider-usage","plugin-controls","integrations","websearch-settings","image-settings","remote-control","opencode-admin","settings-atomic-patches","conversation-permissions","missions"]}"#
            } else {
                "[]"
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    let backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
    let attest = backend.clone();
    let (done_tx, done_rx) = bounded(1);
    platform::spawn(async move {
        let _ = done_tx.try_send(attest.attest_server().await.is_ok());
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(ok) = done_rx.try_recv() {
            assert!(ok, "attest_server failed");
            break;
        }
        assert!(Instant::now() < deadline, "attest_server timeout");
        thread::sleep(Duration::from_millis(5));
    }

    strings::with_locale("fr", || {
        let mut s = base_home_state();
        s.screen.launcher_mut().unwrap().connection = Some(backend.clone());
        settings::fixture_state(&mut s, serde_json::json!({ "locale": "fr" }));
        let mut rt = Runtime::new(s, crate::view, (1280.0, 800.0), Env::new(false, 1.0));
        rt.on_key = Some(|s, event, tx| strings::with_locale("fr", || shell::keys(s, event, tx)));
        settle(&mut rt);

        assert!(clone::host_supports_clone(&rt.state));
        assert!(
            rt.find("new-temporary-tab").is_none(),
            "temporary button must stay hidden when temporary-workspaces is undeclared"
        );
        assert!(
            rt.find(clone::CLONE_BUTTON_KEY).is_some(),
            "Cloner un dépôt must mount when codenomad-rs declares workspace-clone"
        );
        click(&mut rt, clone::CLONE_BUTTON_KEY);
        assert!(clone::is_open(&rt.state));
    });

    stop.store(true, Ordering::SeqCst);
    let _ = std::net::TcpStream::connect(addr);
    let _ = server.join();
}

#[test]
fn version_meta_hides_missing_ui_source_in_pill() {
    strings::with_locale("en", || {
        let missing_ui = super::VersionMeta::from_json(&serde_json::json!({
            "serverVersion": "0.1.0",
            "ui": { "source": "missing" }
        }))
        .expect("serverVersion keeps VersionMeta present");
        assert_eq!(missing_ui.ui_source, None);
        let pill = super::recent::format_version_pill(&missing_ui)
            .expect("version pill keeps app version");
        assert!(
            !pill.contains("missing") && !pill.contains("UI"),
            "version pill must hide UI (missing): got {pill:?}"
        );
        assert!(
            super::VersionMeta::from_json(&serde_json::json!({ "ui": { "source": "missing" } }))
                .is_none(),
            "missing UI without serverVersion must omit version pill"
        );
        let bundled_ui = super::VersionMeta::from_json(&serde_json::json!({
            "serverVersion": "0.1.0",
            "ui": { "source": "bundled" },
            "updateFeed": "preview",
            "update": {
                "version": "1.2.0-dev-20261129-fe2abf08",
                "url": "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.0-dev-20261129-fe2abf08"
            },
            "latestRelease": {
                "version": "1.2.0-dev-20261129-fe2abf08",
                "url": "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.0-dev-20261129-fe2abf08"
            }
        }))
        .expect("bundled UI source stays present");
        assert_eq!(bundled_ui.ui_source.as_deref(), Some("bundled"));
        assert!(
            bundled_ui.update.is_none() && !bundled_ui.update_pending,
            "PR36 launcher must ignore Tauri /api/meta releases until Rune feed is wired"
        );
    });
}
