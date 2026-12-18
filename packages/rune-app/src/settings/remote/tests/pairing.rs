use super::*;
use serde_json::json;

#[test]
fn start_does_not_show_a_pairing_link_replaced_during_device_refresh() {
    platform::block_on(async {
        let origin = "https://tunnel.test";
        let old_id = "11111111-2222-4333-8444-555555555555";
        let new_id = "11111111-2222-4333-8444-555555555556";
        let devices_read = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let resume_devices = Arc::new(tokio::sync::Notify::new());
        let held = devices_read.clone();
        let resume = resume_devices.clone();
        let pairing = Arc::new(Mutex::new(None));
        let state = pairing.clone();
        let server = MockServer::start_async(move |method, path, _| {
            let state = state.clone();
            let held = held.clone();
            let resume = resume.clone();
            async move {
                let connected = |id| {
                    json!({"manageable": true, "enabled": true, "state": "connected",
                        "remoteUrl": origin, "tunnelPairingId": id})
                };
                let body = match (method.as_str(), path.as_str()) {
                    ("POST", "/api/remote-control/start") => {
                        *state.lock().unwrap() = Some(old_id);
                        json!({
                            "status": connected(old_id),
                            "pairing": {
                                "url": format!("{origin}/remote-pair#abcdefghijklmnopqrstuv"),
                                "expiresAt": future_expiry(), "id": old_id,
                            }
                        })
                    }
                    ("GET", "/api/remote-control/status") => state.lock().unwrap().map_or_else(
                        || json!({"manageable": true, "state": "stopped"}),
                        connected,
                    ),
                    ("GET", "/api/remote-control/devices") => {
                        if state.lock().unwrap().is_some() {
                            held.store(true, std::sync::atomic::Ordering::SeqCst);
                            resume.notified().await;
                        }
                        json!({"devices": []})
                    }
                    _ => return (404, "application/json", "{}".to_owned()),
                };
                (200, "application/json", body.to_string())
            }
        })
        .await;
        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "ready", |h| h.remote.snapshot_verified).await;
        click(&mut rt, "remote-control-start");
        pump(&mut rt, "devices requested", |_| {
            devices_read.load(std::sync::atomic::Ordering::SeqCst)
        })
        .await;
        *pairing.lock().unwrap() = Some(new_id);
        resume_devices.notify_one();
        pump(&mut rt, "new pairing observed", |h| {
            h.remote
                .snapshot
                .as_ref()
                .is_some_and(|(status, _)| status.tunnel_pairing_id.as_deref() == Some(new_id))
        })
        .await;
        assert!(rt.state.remote.pairing.is_none());
    });
}

#[test]
fn audit_prefs_direct_link_consumed_after_tunnel_stop() {
    platform::block_on(check_direct_link_after_stop(false, None));
}

#[test]
fn audit_prefs_direct_link_replaced_on_the_same_origin() {
    platform::block_on(check_direct_link_after_stop(
        false,
        Some("11111111-2222-4333-8444-555555555556"),
    ));
}

#[test]
fn audit_prefs_legacy_direct_link_survives_tunnel_stop_and_refresh() {
    platform::block_on(check_direct_link_after_stop(true, None));
}

async fn check_direct_link_after_stop(legacy: bool, next: Option<&'static str>) {
    const ID: &str = "11111111-2222-4333-8444-555555555555";
    let slot = Arc::new(Mutex::new((true, None)));
    let state = slot.clone();
    let server = MockServer::start(move |method, path, _| {
        let mut state = state.lock().unwrap();
        let body = match (method, path) {
            ("GET", "/api/meta") => json!({"apiContract":1,"serverId":"home"}),
            ("GET", "/api/remote-control/devices") => json!({"devices":[]}),
            ("POST", "/api/remote-control/pairings") => {
                state.1 = Some(ID);
                let mut receipt = json!({
                    "url":format!("https://lan.test/remote-pair#{}", "a".repeat(32)),
                    "expiresAt":future_expiry()
                });
                if !legacy {
                    receipt["id"] = json!(ID);
                }
                receipt
            }
            ("GET", "/api/remote-control/status") | ("DELETE", "/api/remote-control") => {
                if method == "DELETE" {
                    state.0 = false;
                }
                let mut status = json!({
                    "manageable":true, "enabled":state.0, "directOrigins":["https://lan.test"],
                    "state":if state.0 { "connected" } else { "stopped" }
                });
                if state.0 {
                    status["remoteUrl"] = json!("https://tunnel.test");
                }
                if !legacy {
                    status["serverId"] = json!("home");
                    status["directPairingId"] = json!(state.1);
                }
                status
            }
            _ => json!({}),
        };
        (200, "application/json", body.to_string())
    })
    .await;
    let mut rt = new_runtime(&server.base);
    let backend = rt.state.shared.borrow().backend.clone().unwrap();
    backend.attest_server().await.unwrap();
    pump(&mut rt, "ready", |s| s.remote.snapshot_verified).await;
    click(&mut rt, "remote-direct-new-link");
    pump(&mut rt, "direct link", |s| s.remote.pairing.is_some()).await;
    click(&mut rt, "remote-control-stop");
    pump(&mut rt, "stopped", |s| s.remote.flight.is_none()).await;
    assert!(rt.find("remote-control-start").is_some());
    assert!(rt.find("remote-control-qr").is_some());
    slot.lock().unwrap().1 = next;
    click(&mut rt, "remote-control-refresh");
    assert!(rt.state.remote.flight.is_some());
    pump(&mut rt, "refreshed", |s| s.remote.flight.is_none()).await;
    assert!(rt.state.remote.snapshot_verified);
    assert_eq!(rt.find("remote-control-qr").is_some(), legacy);
    assert_eq!(rt.a11y_json().contains("/remote-pair#"), legacy);
}

#[test]
fn audit_prefs_refresh_removes_direct_link_replaced_by_a_tunnel_link() {
    platform::block_on(check_replaced_pairing(true));
}

#[test]
fn audit_prefs_preview_receipt_removes_replaced_tunnel_link() {
    platform::block_on(check_replaced_pairing(false));
}

async fn check_replaced_pairing(direct: bool) {
    const OLD: &str = "11111111-2222-4333-8444-555555555555";
    const NEW: &str = "11111111-2222-4333-8444-555555555556";
    let replaced = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let other_window = replaced.clone();
    let server = MockServer::start(move |method, path, _| {
        let body = match (method, path) {
            ("GET", "/api/remote-control/status") | ("PUT", "/api/remote-control/previews") => {
                let id = replaced
                    .load(std::sync::atomic::Ordering::Acquire)
                    .then_some(NEW);
                json!({
                    "manageable":true, "enabled":true, "state":"connected",
                    "remoteUrl":"https://tunnel.test", "directOrigins":["https://lan.test"],
                    "previews":method == "PUT", "tunnelPairingId":id
                })
            }
            ("POST", "/api/remote-control/pairings") => {
                let host = if direct { "lan.test" } else { "tunnel.test" };
                json!({
                    "url":format!("https://{host}/remote-pair#{}", "a".repeat(32)),
                    "expiresAt":future_expiry(), "id":(!direct).then_some(OLD)
                })
            }
            ("GET", "/api/remote-control/devices") => json!({"devices":[]}),
            _ => json!({}),
        };
        (200, "application/json", body.to_string())
    })
    .await;
    let mut rt = new_runtime(&server.base);
    pump(&mut rt, "ready", |s| s.remote.snapshot_verified).await;
    let create = if direct {
        "remote-direct-new-link"
    } else {
        "remote-control-new-link"
    };
    click(&mut rt, create);
    pump(&mut rt, "link issued", |s| s.remote.pairing.is_some()).await;
    assert!(rt.find("remote-control-qr").is_some());
    other_window.store(true, std::sync::atomic::Ordering::Release);
    let update = if direct {
        "remote-control-refresh"
    } else {
        "remote-control-previews-switch"
    };
    click(&mut rt, update);
    pump(&mut rt, "replacement observed", |s| {
        s.remote
            .snapshot
            .as_ref()
            .is_some_and(|(status, _)| status.tunnel_pairing_id.as_deref() == Some(NEW))
    })
    .await;
    assert!(rt.find("remote-control-qr").is_none());
    assert!(!rt.a11y_json().contains("/remote-pair#"));
}

#[test]
fn direct_pairing_discards_a_removed_origin_and_closes_the_menu_on_refresh() {
    platform::block_on(async {
        const LAN: &str = "https://192.168.1.42:9899";
        const SECONDARY: &str = "https://172.20.0.1:9899";
        let expiry = future_expiry();
        let origins = Arc::new(Mutex::new(vec![LAN, SECONDARY]));
        let origin_list = origins.clone();
        let server = MockServer::start(move |method, path, _| {
            let value = match (method, path) {
                ("GET", "/api/remote-control/status") => json!({
                    "manageable": true,
                    "directOrigins": *origin_list.lock().unwrap(),
                }),
                ("GET", "/api/remote-control/devices") => json!({"devices": []}),
                ("GET", "/api/meta") => json!({"localRequest": true}),
                ("GET", "/api/auth/status") => json!({"authenticated": true}),
                ("POST", "/api/remote-control/pairings") => json!({
                    "url": format!("{LAN}/remote-pair#abcdefghijklmnopqrstuv"),
                    "expiresAt": expiry,
                }),
                _ => return (404, "application/json", "{}".into()),
            };
            (200, "application/json", value.to_string())
        })
        .await;

        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "ready", |h| h.remote.snapshot_verified).await;
        click(&mut rt, "remote-direct-origin-trigger");
        click(&mut rt, "option1");
        assert!(find_text(
            &rt.accessibility_json(),
            &format!("Create HTTPS pairing link · {SECONDARY}")
        ));

        // A passive refresh can begin while the menu is open.
        click(&mut rt, "remote-direct-origin-trigger");
        assert!(rt.find("option1").is_some());
        *origins.lock().unwrap() = vec![LAN];
        let refresh = |rt: &mut Runtime<Harness>| {
            rt.update(|h, _| {
                let prefs = h.shared.borrow();
                let backend = prefs.backend.as_ref().unwrap();
                h.remote.start(
                    &prefs,
                    backend,
                    &h.wake,
                    Action::Refresh { explicit: false },
                );
            });
        };
        refresh(&mut rt);
        pump(&mut rt, "secondary origin removed", |h| {
            h.remote.flight.is_none()
        })
        .await;
        assert!(rt.find("remote-direct-origin-content").is_none());
        assert!(find_text(
            &rt.accessibility_json(),
            &format!("Create HTTPS pairing link · {LAN}")
        ));

        *origins.lock().unwrap() = vec![LAN, SECONDARY];
        refresh(&mut rt);
        pump(&mut rt, "secondary origin returned", |h| {
            h.remote.flight.is_none()
        })
        .await;
        assert!(rt.find("remote-direct-origin-content").is_none());
        click(&mut rt, "remote-direct-new-link");
        pump(&mut rt, "paired on the default origin", |h| {
            h.remote.pairing.is_some()
        })
        .await;
        assert!(server.log.lock().unwrap().iter().any(|(m, p, body)| {
            m == "POST"
                && p == "/api/remote-control/pairings"
                && serde_json::from_str::<Value>(body).unwrap()["origin"] == LAN
        }));
    });
}

#[test]
fn pairing_card_renders_scannable_qr_image_in_both_themes() {
    platform::block_on(async {
        let url = "https://codenomad-a1b2c3d4.opentunnel.xyz/remote-pair#abcdefghijklmnopqrstuv";
        let expires = future_expiry();
        let expires_srv = expires.clone();
        let server = MockServer::start(move |method, path, _| match (method, path) {
            ("POST", "/api/remote-control/pairings") => (
                200,
                "application/json",
                json!({ "url": url, "expiresAt": expires_srv }).to_string(),
            ),
            _ => (404, "application/json", json!({}).to_string()),
        })
        .await;
        let backend = Backend::unauthenticated(&server.base).unwrap();
        let pairing = remote::pairing(&backend, None, "https://codenomad-a1b2c3d4.opentunnel.xyz")
            .await
            .unwrap();

        struct QrHarness {
            dark: bool,
            shared: Rc<RefCell<Preferences>>,
            pairing: Pairing,
            copy: pairing_view::Copy,
        }
        for dark in [false, true] {
            let shared = Rc::new(RefCell::new(Preferences::default()));
            shared.borrow_mut().fixture_locale("en");
            let mut rt = Runtime::new(
                QrHarness {
                    dark,
                    shared,
                    pairing: pairing.clone(),
                    copy: pairing_view::Copy::default(),
                },
                |s, cx| {
                    rune_theme_codenomad::settings::render(cx, s.dark, None, |_| {
                        crate::strings::with_locale("en", || {
                            pairing_view::view(
                                &s.pairing,
                                &s.copy,
                                false,
                                &s.shared,
                                |_: &mut QrHarness| None,
                            )
                        })
                    })
                },
                (720.0, 640.0),
                Env::new(dark, 1.0),
            );
            rt.frame(0.02);
            let qr_node = rt
                .elements()
                .into_iter()
                .find(|el| el.key.as_deref() == Some("remote-control-qr"))
                .expect("QR element");
            assert!(
                (qr_node.rect[2] - 180.0).abs() <= 1.0 && (qr_node.rect[3] - 180.0).abs() <= 1.0,
                "unexpected QR size: {:?}",
                qr_node.rect
            );
            let tree = rt.accessibility_json().to_string();
            assert!(tree.contains("\"role\":\"image\""), "dark={dark}: {tree}");
            assert!(
                tree.contains("Remote Control pairing QR code"),
                "dark={dark}"
            );
            assert!(tree.contains(url), "dark={dark}");
        }
    });
}
