use super::*;

#[test]
fn opencode_connect_and_troubleshooting_direct_dispatch() {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(String, String)>::new()));
        let log = requests.clone();
        let connected = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let connected_srv = connected.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let log = log.clone();
                let connected_srv = connected_srv.clone();
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut tmp = [0u8; 4096];
                    let header_end = loop {
                        let Ok(n) = stream.read(&mut tmp).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        raw.extend_from_slice(&tmp[..n]);
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            break pos + 4;
                        }
                    };
                    let head = String::from_utf8_lossy(&raw[..header_end]).into_owned();
                    let content_len = head
                        .lines()
                        .find_map(|line| {
                            let (k, v) = line.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    while raw.len() < header_end + content_len {
                        let Ok(n) = stream.read(&mut tmp).await else {
                            return;
                        };
                        if n == 0 {
                            break;
                        }
                        raw.extend_from_slice(&tmp[..n]);
                    }
                    let first = head.lines().next().unwrap_or_default().to_owned();
                    let body = String::from_utf8_lossy(
                        &raw[header_end..header_end + content_len.min(raw.len() - header_end)],
                    )
                    .into_owned();
                    log.lock().unwrap().push((first.clone(), body.clone()));
                    let reply = if first.starts_with("POST /api/opencode/service") {
                        connected_srv.store(true, std::sync::atomic::Ordering::SeqCst);
                        serde_json::json!({
                            "state": "ready",
                            "serviceState": "ready",
                            "currentVersion": "2.4.2",
                            "daemonVersion": "2.4.2",
                            "minimumVersion": "2.2.3",
                            "recommendedVersion": "2.4.2",
                            "canRestart": true,
                            "canReload": true
                        })
                    } else if connected_srv.load(std::sync::atomic::Ordering::SeqCst) {
                        serde_json::json!({
                            "state": "ready",
                            "serviceState": "ready",
                            "currentVersion": "2.4.2",
                            "daemonVersion": "2.4.2",
                            "minimumVersion": "2.2.3",
                            "recommendedVersion": "2.4.2",
                            "canRestart": true,
                            "canReload": true
                        })
                    } else {
                        serde_json::json!({
                            "state": "ready",
                            "serviceState": "stopped",
                            "currentVersion": "2.4.2",
                            "minimumVersion": "2.2.3",
                            "recommendedVersion": "2.4.2",
                            "canRestart": false,
                            "canReload": false
                        })
                    };
                    let bytes = reply.to_string();
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bytes}",
                        bytes.len()
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                });
            }
        });

        let mut prefs = Preferences::default();
        prefs.fixture();
        prefs.fixture_locale("en");
        let backend =
            crate::backend::Backend::unauthenticated(&format!("http://127.0.0.1:{port}")).unwrap();
        prefs.bind(Some(backend));
        let wake: rune::Waker = std::sync::Arc::new(|| {});
        let mut status = Status::default();

        // Initial read observes disconnected ready executable -> offers Connect and continue.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while status.value.is_none() {
            status.step(&mut prefs, &wake);
            assert!(
                std::time::Instant::now() < deadline,
                "timed out reading initial status"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(status.extras.as_ref().unwrap().can_connect());

        struct Harness {
            status: Status,
            prefs: Preferences,
        }
        let mut rt = rune::Runtime::new(
            Harness { status, prefs },
            |s, cx| {
                rune_theme_codenomad::settings::render(cx, true, None, |_| {
                    crate::strings::with_locale("en", || {
                        view(
                            &s.status,
                            &s.prefs,
                            |_: &mut Harness| {},
                            |_: &mut Harness| {},
                            |s: &mut Harness| &mut s.status,
                        )
                    })
                })
            },
            (780.0, 640.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.02);
        let (x, y) = rt.find("opencode-connect").expect("connect button");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            let mut connected = false;
            rt.update(|s, _| {
                s.status.step(&mut s.prefs, &wake);
                connected = s
                    .status
                    .extras
                    .as_ref()
                    .is_some_and(SetupExtras::is_connected);
            });
            if connected {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "timed out connecting");
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        rt.frame(0.02);
        assert!(rt.find("opencode-connect").is_none());

        // Open Troubleshooting disclosure and verify Reload and Restart dispatch directly
        // without rendering an intermediate confirmation dialog.
        rt.update(|s, _| {
            s.status.troubleshooting_open = true;
        });
        rt.frame(0.02);
        let (x, y) = rt
            .find("opencode-troubleshooting-reload")
            .expect("troubleshooting reload button");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        assert!(rt.find("opencode-troubleshooting-confirm").is_none());
        rt.update(|s, _| {
            assert!(s.status.confirm.is_none());
            assert_eq!(s.status.queued_action, Some(ServiceAction::Reload));
        });

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            let mut reloaded = false;
            rt.update(|s, _| {
                s.status.step(&mut s.prefs, &wake);
                reloaded = s.status.service_flight.is_none()
                    && s.status.feedback == Some(Feedback::Reloaded);
            });
            if reloaded {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "timed out reloading");
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        rt.frame(0.02);

        let (x, y) = rt
            .find("opencode-troubleshooting-restart")
            .expect("troubleshooting restart button");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        assert!(rt.find("opencode-troubleshooting-confirm").is_none());
        rt.update(|s, _| {
            assert!(s.status.confirm.is_none());
            assert_eq!(s.status.queued_action, Some(ServiceAction::Restart));
            s.status.step(&mut s.prefs, &wake);
            assert!(s.status.service_flight.is_some());
        });

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            let mut restarted = false;
            rt.update(|s, _| {
                s.status.step(&mut s.prefs, &wake);
                restarted = s.status.service_flight.is_none();
            });
            if restarted {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "timed out restarting");
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        let log = requests.lock().unwrap();
        assert!(log.iter().any(
            |(first, body)| first.starts_with("POST /api/opencode/service")
                && body.contains("\"restart\":false")
        ));
        assert!(log.iter().any(
            |(first, body)| first.starts_with("POST /api/opencode/service")
                && body.contains("\"reload\":true")
        ));
        assert!(log.iter().any(
            |(first, body)| first.starts_with("POST /api/opencode/service")
                && body.contains("\"restart\":true")
        ));
    });
}

#[test]
fn opencode_binary_change_cancels_in_flight_service_action_and_disables_selector_while_busy() {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (service_hold_tx, service_hold_rx) = bounded::<()>(1);
        let (service_seen_tx, service_seen_rx) = bounded::<()>(1);
        let update_count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let update_count_srv = update_count.clone();
        let server_binary = std::sync::Arc::new(std::sync::Mutex::new("opencode2".to_owned()));
        let server_binary_srv = server_binary.clone();

        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let hold_rx = service_hold_rx.clone();
                let seen_tx = service_seen_tx.clone();
                let updates = update_count_srv.clone();
                let bin = server_binary_srv.clone();
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut tmp = [0u8; 4096];
                    let header_end = loop {
                        let Ok(n) = stream.read(&mut tmp).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        raw.extend_from_slice(&tmp[..n]);
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            break pos + 4;
                        }
                    };
                    let head = String::from_utf8_lossy(&raw[..header_end]).into_owned();
                    let content_len = head
                        .lines()
                        .find_map(|line| {
                            let (k, v) = line.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    while raw.len() < header_end + content_len {
                        let Ok(n) = stream.read(&mut tmp).await else {
                            return;
                        };
                        if n == 0 {
                            break;
                        }
                        raw.extend_from_slice(&tmp[..n]);
                    }
                    let first = head.lines().next().unwrap_or_default().to_owned();
                    let body: serde_json::Value = if content_len > 0 {
                        serde_json::from_slice(
                            &raw[header_end..header_end + content_len.min(raw.len() - header_end)],
                        )
                        .unwrap_or(serde_json::Value::Null)
                    } else {
                        serde_json::Value::Null
                    };

                    let (status_code, reply) = if first.starts_with("GET /api/meta") {
                        (200, serde_json::json!({"version": "1.0.0"}))
                    } else if first.starts_with("GET /api/storage/config/ui") {
                        (200, serde_json::json!({}))
                    } else if first.starts_with("GET /api/storage/config/server") {
                        let current = bin.lock().unwrap().clone();
                        (
                            200,
                            serde_json::json!({"logLevel": "INFO", "opencodeBinary": current}),
                        )
                    } else if first.starts_with("PATCH /api/storage/config/server") {
                        if let Some(next) = body["opencodeBinary"].as_str() {
                            *bin.lock().unwrap() = next.to_owned();
                        }
                        let current = bin.lock().unwrap().clone();
                        (
                            200,
                            serde_json::json!({"logLevel": "INFO", "opencodeBinary": current}),
                        )
                    } else if first.starts_with("GET /api/storage/state/ui")
                        || first.starts_with("PATCH /api/storage/state/ui")
                    {
                        (
                            200,
                            serde_json::json!({
                                "opencodeBinaries": [
                                    {"path": "/alt/opencode2", "version": "2.4.3", "lastUsed": 10}
                                ]
                            }),
                        )
                    } else if first.starts_with("POST /api/storage/binaries/validate") {
                        (200, serde_json::json!({"valid": true, "version": "2.4.3"}))
                    } else if first.starts_with("POST /api/opencode/service") {
                        let _ = seen_tx.try_send(());
                        let _ = hold_rx.recv().await;
                        (
                            502,
                            serde_json::json!({"error": "OpenCode selection changed during activation"}),
                        )
                    } else if first.starts_with("GET /api/opencode/update") {
                        updates.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        (
                            200,
                            serde_json::json!({
                                "state": "ready",
                                "serviceState": "stopped",
                                "currentVersion": "2.4.2",
                                "minimumVersion": "2.2.3",
                                "recommendedVersion": "2.4.2",
                                "canRestart": false,
                                "canReload": false
                            }),
                        )
                    } else if first.starts_with("GET /api/opencode/login-start") {
                        (200, serde_json::json!({"state": "disabled"}))
                    } else {
                        (200, serde_json::json!({}))
                    };
                    let bytes = reply.to_string();
                    let reason = if status_code == 200 { "OK" } else { "ERR" };
                    let response = format!(
                        "HTTP/1.1 {status_code} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bytes}",
                        bytes.len()
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                });
            }
        });

        let wake: rune::Waker = std::sync::Arc::new(|| {});
        let backend = crate::backend::Backend::connect(&format!("http://127.0.0.1:{port}"), "")
            .await
            .unwrap();
        let mut prefs = Preferences::default();
        prefs.bind(Some(backend));
        prefs.show_opencode();

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while !prefs.opencode_binary_available() {
            prefs.poll();
            assert!(
                std::time::Instant::now() < deadline,
                "timed out hydrating preferences"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        let mut status = Status::default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while status.value.is_none() {
            prefs.poll();
            status.step(&mut prefs, &wake);
            assert!(
                std::time::Instant::now() < deadline,
                "timed out reading initial opencode status"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let updates_before = update_count.load(std::sync::atomic::Ordering::SeqCst);

        // Start a Connect action and verify the executable selector is disabled while busy.
        status.queued_action = Some(ServiceAction::Connect);
        status.step(&mut prefs, &wake);
        assert!(status.service_flight.is_some());
        tokio::time::timeout(std::time::Duration::from_secs(2), service_seen_rx.recv())
            .await
            .expect("service POST seen")
            .unwrap();
        assert!(
            !status.executable.select_saved(&mut prefs, "/alt/opencode2"),
            "saved selection must be blocked while a service action is in flight"
        );

        let shared_prefs = Rc::new(RefCell::new(prefs));
        struct ExecHarness {
            status: Status,
            shared: Rc<RefCell<Preferences>>,
        }
        let mut rt = rune::Runtime::new(
            ExecHarness {
                status,
                shared: shared_prefs.clone(),
            },
            |s, cx| {
                let prefs = s.shared.borrow();
                rune_theme_codenomad::settings::render(cx, true, None, |_| {
                    crate::strings::with_locale("en", || {
                        executable_view(
                            &s.status,
                            &prefs,
                            &s.shared,
                            None,
                            |h: &mut ExecHarness| &mut h.status,
                        )
                    })
                })
            },
            (780.0, 480.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.02);
        let tree = rt.accessibility_json().to_string();
        assert!(
            tree.contains("\"disabled\""),
            "executable selector controls must be disabled during in-flight service action"
        );

        // Simulate the selected binary changing concurrently while the in-flight service POST
        // fails with 502; stepping must drop the stale flight without surfacing action_error
        // or stale feedback, and schedule a fresh status read.
        let mut status = Status::default();
        rt.update(|s, _| {
            status = std::mem::take(&mut s.status);
        });
        drop(rt);
        let mut prefs = Rc::try_unwrap(shared_prefs)
            .ok()
            .expect("single owner")
            .into_inner();
        assert!(prefs.select_opencode_binary("/alt/opencode2", None, 20));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while prefs.opencode_binary().as_deref() != Some("/alt/opencode2") {
            prefs.poll();
            assert!(
                std::time::Instant::now() < deadline,
                "timed out switching binary"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        status.feedback = Some(Feedback::Reloaded);
        status.queued_action = Some(ServiceAction::Restart);
        let _ = service_hold_tx.try_send(());
        tokio::time::sleep(std::time::Duration::from_millis(40)).await;

        status.step(&mut prefs, &wake);
        assert!(status.service_flight.is_none());
        assert!(status.queued_action.is_none());
        assert!(!status.action_error);
        assert!(status.feedback.is_none());

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while update_count.load(std::sync::atomic::Ordering::SeqCst) <= updates_before {
            prefs.poll();
            status.step(&mut prefs, &wake);
            assert!(
                std::time::Instant::now() < deadline,
                "timed out refreshing status after binary change"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(!status.action_error);
        assert!(status.feedback.is_none());
    });
}

#[test]
fn opencode_legacy_replacement_confirms_and_submits_replace_legacy_payload() {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(String, String)>::new()));
        let log_srv = requests.clone();
        let replaced = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let replaced_srv = replaced.clone();

        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let log = log_srv.clone();
                let replaced = replaced_srv.clone();
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut tmp = [0u8; 4096];
                    let header_end = loop {
                        let Ok(n) = stream.read(&mut tmp).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        raw.extend_from_slice(&tmp[..n]);
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            break pos + 4;
                        }
                    };
                    let head = String::from_utf8_lossy(&raw[..header_end]).into_owned();
                    let content_len = head
                        .lines()
                        .find_map(|line| {
                            let (k, v) = line.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    while raw.len() < header_end + content_len {
                        let Ok(n) = stream.read(&mut tmp).await else {
                            return;
                        };
                        if n == 0 {
                            break;
                        }
                        raw.extend_from_slice(&tmp[..n]);
                    }
                    let first = head.lines().next().unwrap_or_default().to_owned();
                    let body = String::from_utf8_lossy(
                        &raw[header_end..header_end + content_len.min(raw.len() - header_end)],
                    )
                    .into_owned();
                    log.lock().unwrap().push((first.clone(), body.clone()));
                    let reply = if first.starts_with("GET /api/meta") {
                        serde_json::json!({"localRequest": true})
                    } else if first.starts_with("POST /api/opencode/update") {
                        replaced.store(true, std::sync::atomic::Ordering::SeqCst);
                        serde_json::json!({"success": true, "version": "2.4.2"})
                    } else if replaced.load(std::sync::atomic::Ordering::SeqCst) {
                        serde_json::json!({
                            "state": "ready",
                            "serviceState": "ready",
                            "currentVersion": "2.4.2",
                            "daemonVersion": "2.4.2",
                            "minimumVersion": "2.2.3",
                            "recommendedVersion": "2.4.2",
                            "latestVersion": "2.4.2",
                            "updateAvailable": false,
                            "canUpgrade": false,
                            "binaryPath": "/usr/local/bin/opencode"
                        })
                    } else {
                        serde_json::json!({
                            "state": "update_required",
                            "currentVersion": "1.15.1",
                            "minimumVersion": "2.2.3",
                            "recommendedVersion": "2.4.2",
                            "latestVersion": "2.4.2",
                            "updateAvailable": true,
                            "canUpgrade": true,
                            "binaryPath": "/usr/local/bin/opencode",
                            "legacyReplacement": {
                                "path": "/usr/local/bin/opencode",
                                "version": "1.15.1"
                            }
                        })
                    };
                    let bytes = reply.to_string();
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bytes}",
                        bytes.len()
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                });
            }
        });

        let mut prefs = Preferences::default();
        prefs.fixture();
        prefs.fixture_locale("en");
        let backend =
            crate::backend::Backend::unauthenticated(&format!("http://127.0.0.1:{port}")).unwrap();
        prefs.bind(Some(backend));
        let wake: rune::Waker = std::sync::Arc::new(|| {});
        let mut status = Status::default();

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while status.value.is_none() {
            status.step(&mut prefs, &wake);
            assert!(
                std::time::Instant::now() < deadline,
                "timed out reading initial legacy status"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(status.value.as_ref().unwrap().can_upgrade);
        assert!(status.value.as_ref().unwrap().legacy_replacement.is_some());

        struct Harness {
            status: Status,
            prefs: Preferences,
            wake: rune::Waker,
        }
        let mut rt = rune::Runtime::new(
            Harness {
                status,
                prefs,
                wake: wake.clone(),
            },
            |s, cx| {
                rune_theme_codenomad::settings::render(cx, true, None, |_| {
                    crate::strings::with_locale("en", || {
                        view(
                            &s.status,
                            &s.prefs,
                            |h: &mut Harness| h.status.start(&mut h.prefs, Some(h.wake.clone())),
                            |_: &mut Harness| {},
                            |h: &mut Harness| &mut h.status,
                        )
                    })
                })
            },
            (780.0, 640.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.02);

        let (x, y) = rt.find("opencode-install").expect("legacy replace button");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);

        // Confirmation alertdialog appears using settings.opencode.setup.legacy.confirm, no POST yet.
        assert!(rt.find("opencode-legacy-confirm").is_some());
        let expected_confirm = rune_theme_codenomad::catalogue::format(
            "en",
            "settings.opencode.setup.legacy.confirm",
            &[("version", "1.15.1"), ("path", "/usr/local/bin/opencode")],
        );
        let tree = rt.accessibility_json().to_string();
        assert!(
            tree.contains(&expected_confirm),
            "confirmation dialog must display settings.opencode.setup.legacy.confirm"
        );
        assert!(
            !requests
                .lock()
                .unwrap()
                .iter()
                .any(|(first, _)| first.starts_with("POST /api/opencode/update")),
            "must not POST before user confirms"
        );

        // Cancel button autofocuses; Escape dismisses without posting.
        let mut focused = None;
        rt.update(|_, tx| focused = tx.focused().map(str::to_owned));
        assert_eq!(focused.as_deref(), Some("opencode-legacy-confirm-cancel"));
        rt.key(rune::Key::Escape.into());
        rt.frame(0.02);
        assert!(rt.find("opencode-legacy-confirm").is_none());

        // Reopen and confirm -> verifies local offer and POSTs replaceLegacy payload.
        let (x, y) = rt
            .find("opencode-install")
            .expect("legacy replace button after cancel");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        let (x, y) = rt
            .find("opencode-legacy-confirm-proceed")
            .expect("legacy confirm proceed");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        assert!(rt.find("opencode-legacy-confirm").is_none());

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            let mut done = false;
            rt.update(|s, _| {
                s.prefs.poll();
                s.status.step(&mut s.prefs, &wake);
                done = !s.prefs.opencode_install.busy()
                    && s.status.value.as_ref().and_then(|v| v.current.as_deref()) == Some("2.4.2");
            });
            if done {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out completing legacy replacement install"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        let log = requests.lock().unwrap();
        let (_, post_body) = log
            .iter()
            .find(|(first, _)| first.starts_with("POST /api/opencode/update"))
            .expect("POST /api/opencode/update");
        let parsed: serde_json::Value = serde_json::from_str(post_body).unwrap();
        assert_eq!(
            parsed,
            serde_json::json!({
                "replaceLegacy": {
                    "path": "/usr/local/bin/opencode",
                    "version": "1.15.1"
                }
            })
        );
    });
}

#[test]
fn a_failed_restart_is_said_when_the_registry_cannot_be_reached() {
    struct Harness {
        status: Status,
        prefs: Preferences,
    }
    let mut status = Status::default();
    status.fixture();
    status.action_error = true;
    let mut rt = rune::Runtime::new(
        Harness {
            status,
            prefs: Preferences::default(),
        },
        |s, cx| {
            rune_theme_codenomad::settings::render(cx, true, None, |_| {
                crate::strings::with_locale("en", || {
                    view(
                        &s.status,
                        &s.prefs,
                        |_: &mut Harness| {},
                        |_: &mut Harness| {},
                        |h: &mut Harness| &mut h.status,
                    )
                })
            })
        },
        (780.0, 640.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.02);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("The OpenCode action could not be completed"));
}
