use super::*;
use serde_json::json;

#[test]
fn delayed_port_save_confirms_by_readback_without_repeating_the_patch() {
    platform::block_on(async {
        let release = Arc::new(tokio::sync::Notify::new());
        let held = release.clone();
        let config = Arc::new(Mutex::new(json!({"listeningMode":"all"})));
        let server = MockServer::start_async(move |method, path, body| {
            let held = held.clone();
            let config = config.clone();
            async move {
                let value = match (method.as_str(), path.as_str()) {
                    ("GET", "/api/meta") => {
                        json!({"listeningMode":"all","localRequest":true,"remotePort":9898})
                    }
                    ("GET", "/api/remote-control/status") => json!({"manageable":true}),
                    ("GET", "/api/remote-control/devices") => json!({"devices":[]}),
                    ("GET", "/api/storage/config/server?authoritative=1") => {
                        config.lock().unwrap().clone()
                    }
                    ("PATCH", "/api/storage/config/server") => {
                        held.notified().await;
                        let patch: Value = serde_json::from_str(&body).unwrap();
                        config.lock().unwrap()["httpsPort"] = patch["httpsPort"].clone();
                        return (500, "application/json", "{}".into());
                    }
                    _ => json!({}),
                };
                (200, "application/json", value.to_string())
            }
        })
        .await;
        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "listener", |s| {
            s.remote.snapshot_verified && s.remote.direct.meta_loaded()
        })
        .await;
        click(&mut rt, "remote-https-port");
        rt.paste("10443");
        rt.frame(0.02);
        click(&mut rt, "remote-https-port-save");
        rt.update(|s, _| {
            let prefs = s.shared.borrow();
            s.remote.poll(&prefs, &s.wake);
            assert!(!s.remote.direct.mode_idle());
        });
        release.notify_one();
        pump(&mut rt, "confirmed port", |s| {
            s.remote.direct.restart_notice_shown()
        })
        .await;
        let log = server.log.lock().unwrap();
        let mut patches = log.iter().filter(|(m, _, _)| m == "PATCH");
        let patch: Value = serde_json::from_str(&patches.next().unwrap().2).unwrap();
        assert_eq!(patch, json!({"httpsPort":10443}));
        assert!(patches.next().is_none());
        assert!(
            log.iter()
                .skip_while(|(m, _, _)| m != "PATCH")
                .any(|(m, path, _)| m == "GET"
                    && path == "/api/storage/config/server?authoritative=1")
        );
    });
}

#[test]
fn audit_prefs_listening_change_can_be_undone_before_restart() {
    platform::block_on(async {
        let server = MockServer::start(|method, path, body| {
            let value = match (method, path) {
                ("GET", "/api/meta") => json!({"listeningMode":"all","localRequest":true}),
                ("GET", "/api/remote-control/status") => json!({"manageable":true}),
                ("GET", "/api/remote-control/devices") => json!({"devices":[]}),
                ("PATCH", "/api/storage/config/server") => serde_json::from_str(body).unwrap(),
                _ => json!({}),
            };
            (200, "application/json", value.to_string())
        })
        .await;
        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "listening", |s| s.remote.direct.meta_loaded()).await;
        for _ in 0..2 {
            click(&mut rt, "remote-listening-mode-switch");
            click(&mut rt, "remote-listening-confirm-apply");
            pump(&mut rt, "saved", |s| {
                s.remote.direct.mode_idle() && s.remote.direct.meta_loaded()
            })
            .await;
        }
        let log = server.log.lock().unwrap();
        let patches: Vec<Value> = log
            .iter()
            .filter(|(method, _, _)| method == "PATCH")
            .map(|(_, _, body)| serde_json::from_str(body).unwrap())
            .collect();
        assert_eq!(
            patches,
            [
                json!({"listeningMode":"local"}),
                json!({"listeningMode":"all"})
            ]
        );
    });
}

#[test]
fn audit_prefs_reopening_after_failed_config_read_keeps_confirmed_listening_mode_until_retry() {
    platform::block_on(async {
        let config = Arc::new(Mutex::new(Some(json!({"listeningMode":"local"}))));
        let stored = config.clone();
        let server = MockServer::start(move |method, path, body| {
            let value = match (method, path) {
                ("GET", "/api/meta") => json!({"listeningMode":"local","localRequest":true}),
                ("GET", "/api/auth/status") => json!({"authenticated":true}),
                ("GET", "/api/remote-control/status") => json!({"manageable":true}),
                ("GET", "/api/remote-control/devices") => json!({"devices":[]}),
                ("GET", "/api/storage/config/server?authoritative=1") => {
                    let Some(doc) = stored.lock().unwrap().clone() else {
                        return (503, "application/json", "{}".into());
                    };
                    doc
                }
                ("PATCH", "/api/storage/config/server") => {
                    let doc: Value = serde_json::from_str(body).unwrap();
                    *stored.lock().unwrap() = Some(doc.clone());
                    doc
                }
                _ => return (404, "application/json", "{}".into()),
            };
            (200, "application/json", value.to_string())
        })
        .await;
        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "local listener", |s| s.remote.direct.meta_loaded()).await;
        click(&mut rt, "trigger");
        click(&mut rt, "remote-listening-mode-switch");
        click(&mut rt, "remote-listening-confirm-apply");
        pump(&mut rt, "all saved", |s| {
            s.remote.direct.restart_notice_shown()
        })
        .await;
        let saved = config.lock().unwrap().take().unwrap();
        assert_eq!(saved["listeningMode"], "all");

        rt.update(|s, _| s.remote.close());
        pump(&mut rt, "reopened", |s| s.remote.direct.meta_loaded()).await;
        if rt.find("remote-access-refresh").is_none() {
            click(&mut rt, "trigger");
        }
        assert!(find_text(
            &rt.accessibility_json(),
            "Restart the server to apply the change."
        ));
        assert!(rt.a11y_json().contains("\"alert\""));
        assert!(find_text(&rt.accessibility_json(), "Retry"));
        click(&mut rt, "remote-listening-mode-switch");
        assert!(rt.find("remote-listening-confirm-apply").is_none());

        *config.lock().unwrap() = Some(saved);
        click(&mut rt, "remote-access-refresh");
        pump(&mut rt, "config recovered", |s| {
            s.remote.direct.meta_loaded()
        })
        .await;
        assert!(!rt.a11y_json().contains("\"alert\""));
        click(&mut rt, "remote-listening-mode-switch");
        assert!(find_text(&rt.accessibility_json(), "Limit to this device"));
    });
}

#[test]
fn direct_access_listening_mode_password_and_addresses_flow() {
    platform::block_on(async {
        const LAN: &str = "https://192.168.1.42:9899";
        const INTERNAL: &str = "https://172.20.0.1:9899";
        let expiry = future_expiry();
        let authenticated = Arc::new(Mutex::new(true));
        let auth_srv = authenticated.clone();
        let config = Mutex::new(json!({"listeningMode":"all"}));
        let server = MockServer::start(move |method, path, body| match (method, path) {
            ("GET", "/api/remote-control/status") => (
                200,
                "application/json",
                json!({
                    "manageable": true,
                    "enabled": false,
                    "startsOnLaunch": true,
                    "state": "error",
                    "error": "Relay unreachable",
                    "directOrigins": [INTERNAL, LAN],
                })
                .to_string(),
            ),
            ("GET", "/api/remote-control/devices") => {
                (200, "application/json", json!({"devices": []}).to_string())
            }
            ("POST", "/api/remote-control/pairings") => (
                200,
                "application/json",
                json!({
                    "url": format!("{INTERNAL}/remote-pair#abcdefghijklmnopqrstuv&tlsPin={}", "ab".repeat(32)),
                    "expiresAt": expiry,
                })
                .to_string(),
            ),
            ("GET", "/api/meta") => (
                200,
                "application/json",
                json!({
                    "capabilities": ["server-restart"],
                    "listeningMode": "all",
                    "listeningLocked": false,
                    "localRequest": true,
                    "host": "0.0.0.0",
                    "localUrl": "http://127.0.0.1:9898",
                    "addresses": [
                        {"ip": "192.168.1.42", "family": "ipv4", "scope": "external", "remoteUrl": LAN},
                        {"ip": "172.20.0.1", "family": "ipv4", "scope": "internal", "remoteUrl": INTERNAL}
                    ]
                })
                .to_string(),
            ),
            ("GET", "/api/auth/status") => {
                let authed = *auth_srv.lock().unwrap();
                let body = if authed {
                    json!({"authenticated": true, "username": "operator", "passwordUserProvided": false})
                } else {
                    json!({"authenticated": false})
                };
                (200, "application/json", body.to_string())
            }
            ("GET", "/api/storage/config/server?authoritative=1") => {
                (200, "application/json", config.lock().unwrap().to_string())
            }
            ("PATCH", "/api/storage/config/server") => {
                let v: Value = serde_json::from_str(body).unwrap();
                *config.lock().unwrap() = v.clone();
                (200, "application/json", v.to_string())
            }
            ("POST", "/api/auth/password") => {
                let v: Value = serde_json::from_str(body).unwrap();
                if v["password"] == "conflict-pass" {
                    (409, "text/plain", "Server password is provided via CLI/env".into())
                } else {
                    // Matches server-rs/src/auth/mod.rs: saving a password revokes the session.
                    *auth_srv.lock().unwrap() = false;
                    (
                        200,
                        "application/json",
                        json!({"ok": true, "username": "operator", "passwordUserProvided": true})
                            .to_string(),
                    )
                }
            }
            _ => (404, "application/json", json!({"error": "not found"}).to_string()),
        })
        .await;

        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "direct-load", |h| {
            h.remote.snapshot.is_some() && h.remote.direct.meta_loaded()
        })
        .await;

        let tree = rt.accessibility_json();
        // Failed resume with startsOnLaunch keeps Stop available alongside Start.
        assert!(rt.find("remote-control-start").is_some());
        assert!(rt.find("remote-control-stop").is_some());
        assert!(find_text(&tree, "Relay unreachable"));
        // Direct access disclosure auto-opens when listeningMode == "all".
        assert!(rt.find("remote-listening-mode-switch").is_some());
        assert!(find_text(&tree, "http://127.0.0.1:9898"));
        assert!(rt.find("remote-address-qr-http://127.0.0.1:9898").is_none());
        assert!(find_text(&tree, LAN));
        assert!(!find_text(&tree, INTERNAL));
        assert!(find_text(
            &tree,
            &format!("Create HTTPS pairing link · {LAN}")
        ));

        click(&mut rt, "remote-direct-origin-trigger");
        let tree = rt.accessibility_json().to_string();
        assert!(
            tree.find(&format!("\"name\":\"{LAN}\"")).unwrap()
                < tree.find(&format!("\"name\":\"{INTERNAL}\"")).unwrap()
        );
        click(&mut rt, "option1");
        click(&mut rt, "remote-direct-new-link");
        pump(&mut rt, "direct-pairing", |h| h.remote.pairing.is_some()).await;
        assert!(rt.find("remote-control-qr").is_some());
        assert!(
            rt.state
                .remote
                .pairing
                .as_ref()
                .unwrap()
                .pairing
                .url
                .ends_with(&format!("&tlsPin={}", "ab".repeat(32)))
        );
        assert!(server.log.lock().unwrap().iter().any(|(m, p, body)| {
            m == "POST"
                && p == "/api/remote-control/pairings"
                && serde_json::from_str::<Value>(body).unwrap()["origin"] == INTERNAL
        }));

        // Expanding other addresses reveals the secondary interface.
        click(&mut rt, "remote-addresses-toggle-other");
        let lan_qr = format!("remote-address-qr-image-{LAN}");
        let internal_qr = format!("remote-address-qr-image-{INTERNAL}");
        let lan_toggle = format!("remote-address-qr-{LAN}");
        click(&mut rt, &lan_toggle);
        assert!(rt.find(&lan_qr).is_some());
        assert!(rt.find(&internal_qr).is_none());
        assert!(find_text(
            &rt.accessibility_json(),
            &format!("Hide QR · {LAN}")
        ));
        click(&mut rt, &format!("remote-address-qr-{INTERNAL}"));
        click(&mut rt, &lan_toggle);
        assert!(rt.find(&lan_qr).is_none());
        assert!(rt.find(&internal_qr).is_some());

        // Listening mode switch requires confirmation before PATCHing server config.
        click(&mut rt, "remote-listening-mode-switch");
        assert!(rt.find("remote-listening-confirm-apply").is_some());
        click(&mut rt, "remote-listening-confirm-apply");
        pump(&mut rt, "listening-mode-apply", |h| {
            h.remote.direct.restart_notice_shown()
        })
        .await;
        assert!(find_text(
            &rt.accessibility_json(),
            "Restart the server to apply the change."
        ));

        assert!(rt.find("remote-server-restart").is_some());

        // Password form: local validation catches too-short and mismatch before hitting server.
        click(&mut rt, "remote-password-toggle");
        rt.update(|s, _| {
            s.remote.direct.set_password_drafts("short", "short");
        });
        rt.frame(0.02);
        click(&mut rt, "remote-password-save");
        assert!(find_text(
            &rt.accessibility_json(),
            "Password must be at least 8 characters."
        ));

        rt.update(|s, _| {
            s.remote
                .direct
                .set_password_drafts("long-enough-1", "different-pass");
        });
        rt.frame(0.02);
        click(&mut rt, "remote-password-save");
        assert!(find_text(
            &rt.accessibility_json(),
            "Passwords do not match."
        ));

        // Server 409 conflict surfaces the plain-text error while keeping the form open.
        rt.update(|s, _| {
            s.remote
                .direct
                .set_password_drafts("conflict-pass", "conflict-pass");
        });
        rt.frame(0.02);
        click(&mut rt, "remote-password-save");
        pump(&mut rt, "password-conflict", |h| {
            h.remote.direct.password_idle()
        })
        .await;
        assert!(find_text(
            &rt.accessibility_json(),
            "Server password is provided via CLI/env"
        ));

        // Valid save closes the form, wipes password drafts, and re-reads /api/auth/status
        // so a revoked session is no longer presented as authenticated.
        rt.update(|s, _| {
            s.remote
                .direct
                .set_password_drafts("new-valid-pass", "new-valid-pass");
        });
        rt.frame(0.02);
        click(&mut rt, "remote-password-save");
        pump(&mut rt, "password-save", |h| {
            h.remote.direct.password_saved()
        })
        .await;
        assert!(rt.find("remote-password-new").is_none());
        assert!(find_text(
            &rt.accessibility_json(),
            "Authentication status unavailable."
        ));
        assert!(rt.state.remote.direct.password_drafts_empty());
        // Before restart, advertised addresses still reflect live /api/meta ("all").
        assert!(find_text(
            &rt.accessibility_json(),
            "https://192.168.1.42:9899"
        ));

        let requests = server.log.lock().unwrap();
        assert!(requests.iter().any(|(m, p, b)| m == "PATCH"
            && p == "/api/storage/config/server"
            && b.contains("\"local\"")));
    });
}

#[test]
fn direct_access_client_errors_localize_while_server_errors_surface_verbatim() {
    fn fr_view(s: &Harness, cx: &mut rune::Cx<Harness>) -> El {
        localized_view(s, cx, "fr")
    }

    platform::block_on(async {
        let server = MockServer::start(move |method, path, body| match (method, path) {
            ("GET", "/api/remote-control/status") => (
                200,
                "application/json",
                json!({
                    "manageable": true,
                    "enabled": false,
                    "state": "stopped",
                    "pairedDevices": 0,
                })
                .to_string(),
            ),
            ("GET", "/api/remote-control/devices") => {
                (200, "application/json", json!({"devices": []}).to_string())
            }
            ("GET", "/api/meta") => (
                200,
                "application/json",
                json!({
                    "listeningMode": "all",
                    "localRequest": true,
                    "localUrl": "http://127.0.0.1:9898",
                    "addresses": []
                })
                .to_string(),
            ),
            ("GET", "/api/auth/status") => (
                200,
                "application/json",
                json!({"authenticated": true, "username": "codenomad", "passwordUserProvided": true})
                    .to_string(),
            ),
            ("GET", "/api/storage/config/server?authoritative=1") => (
                200,
                "application/json",
                json!({"listeningMode":"all"}).to_string(),
            ),
            ("PATCH", "/api/storage/config/server") => (400, "application/json", String::new()),
            ("POST", "/api/auth/password") => {
                if body.contains("unconfirmed-pass") {
                    (200, "application/json", json!({"ok": false}).to_string())
                } else {
                    (
                        409,
                        "application/json",
                        json!({"error": "Server password is provided via CLI/env"}).to_string(),
                    )
                }
            }
            _ => (
                404,
                "application/json",
                json!({"error": "not found"}).to_string(),
            ),
        })
        .await;

        let wake: Waker = Arc::new(|| {});
        let shared = Rc::new(RefCell::new(Preferences::default()));
        {
            let mut prefs = shared.borrow_mut();
            prefs.fixture_locale("fr");
            prefs.backend = Some(Backend::unauthenticated(&server.base).unwrap());
            prefs.window_wake = Some(wake.clone());
        }
        let mut rt = Runtime::new(
            Harness {
                chat: false,
                shared,
                remote: Remote::default(),
                wake,
            },
            fr_view,
            (960.0, 2000.0),
            Env::new(false, 1.0),
        );

        pump(&mut rt, "initial-load-fr", |h| {
            h.remote.snapshot.is_some() && h.remote.direct.meta_loaded()
        })
        .await;

        // Rejected listening-mode PATCH must display localized French error, not English Rust prose.
        click(&mut rt, "remote-listening-mode-switch");
        click(&mut rt, "remote-listening-confirm-apply");
        pump(&mut rt, "listening-mode-rejected", |h| {
            h.remote.direct.mode_idle()
        })
        .await;
        let tree = rt.accessibility_json();
        let expected_fr = crate::strings::with_locale("fr", || t("settings.preferenceSaveFailed"));
        assert_eq!(count_text(&tree, expected_fr), 1);
        assert!(!find_text(&tree, "Listening mode change"));

        // Unconfirmed password response (ok: false) must also display the localized French error
        // independently on the password card.
        click(&mut rt, "remote-password-toggle");
        rt.update(|s, _| {
            s.remote
                .direct
                .set_password_drafts("unconfirmed-pass", "unconfirmed-pass");
        });
        rt.frame(0.02);
        click(&mut rt, "remote-password-save");
        pump(&mut rt, "password-unconfirmed", |h| {
            h.remote.direct.password_idle()
        })
        .await;
        assert!(
            server
                .log
                .lock()
                .unwrap()
                .iter()
                .any(|(m, p, b)| m == "POST"
                    && p == "/api/auth/password"
                    && b.contains("unconfirmed-pass"))
        );
        let tree = rt.accessibility_json();
        assert_eq!(count_text(&tree, expected_fr), 2);
        assert!(!find_text(&tree, "Password update was not confirmed"));

        // Explicit server error message still surfaces verbatim.
        rt.update(|s, _| {
            s.remote
                .direct
                .set_password_drafts("conflict-pass", "conflict-pass");
        });
        rt.frame(0.02);
        click(&mut rt, "remote-password-save");
        pump(&mut rt, "password-server-error", |h| {
            h.remote.direct.password_idle()
        })
        .await;
        assert!(find_text(
            &rt.accessibility_json(),
            "Server password is provided via CLI/env"
        ));
    });
}
