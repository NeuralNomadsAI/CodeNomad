use super::*;
use crate::{launcher::clone, platform, settings, strings};
use codenomad_client::bounded;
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
    let deadline = Instant::now() + Duration::from_secs(30);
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

        // Both top actions mount: Clone (left) and Temporary (right).
        let temp_pos = rt.find("new-temporary-tab").expect("new-temporary-tab");
        let clone_pos = rt.find(clone::CLONE_BUTTON_KEY).expect("clone-repository");
        assert!(
            clone_pos.0 < temp_pos.0,
            "Clone must be left of Temporary: clone={clone_pos:?} temp={temp_pos:?}"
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
        let deadline = Instant::now() + Duration::from_secs(30);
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
        let deadline = Instant::now() + Duration::from_secs(30);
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
fn clone_dialog_blocks_escape_while_cloning_and_handles_non_ascii_urls() {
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
                let wait_until = Instant::now() + Duration::from_secs(30);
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
    let deadline = Instant::now() + Duration::from_secs(30);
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

        click(&mut rt, dialogs::CLONE_SUBMIT_BUTTON);
        send_key(&mut rt, Key::Escape, Mods::default());
        assert!(
            clone::is_open(&rt.state),
            "Escape must keep the dialog open while cloning"
        );

        release.store(true, Ordering::SeqCst);
        let deadline = Instant::now() + Duration::from_secs(30);
        while !rt
            .elements()
            .iter()
            .any(|n| n.role == "alert" && n.text.as_deref() == Some("Clone rejected"))
        {
            assert!(Instant::now() < deadline, "missing inline clone error");
            thread::sleep(Duration::from_millis(10));
            settle(&mut rt);
        }
        assert!(clone::is_open(&rt.state));
        send_key(&mut rt, Key::Escape, Mods::default());
        assert!(!clone::is_open(&rt.state));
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
    let deadline = Instant::now() + Duration::from_secs(30);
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

        assert!(clone::supports_clone(&rt.state));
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
