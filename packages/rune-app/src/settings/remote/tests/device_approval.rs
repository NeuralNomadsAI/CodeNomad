use super::*;
use serde_json::json;

#[test]
fn browser_device_approval_can_approve_and_refuse_without_host_authority() {
    platform::block_on(async {
        let step = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let server_step = step.clone();
        let server = MockServer::start(move |method, path, _| {
            let body = match (method, path) {
                ("GET", "/api/meta") => json!({
                    "serverId":"tunnel-host","apiContract":1,"localRequest":false,
                    "capabilities":["remote-control","device-approval"]
                }),
                ("GET", "/api/remote-control/device-requests") => {
                    let step = server_step.load(std::sync::atomic::Ordering::Acquire);
                    let pending = (step < 2).then(|| json!({
                        "id":format!("request-{step}"),"device":"Android · Chrome","createdAt":"2026-12-07T03:04:05Z"
                    }));
                    json!({"pending":pending,"devices":[]})
                }
                ("POST", "/api/remote-control/device-requests/decision") => {
                    server_step.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                    return (204, "application/json", String::new());
                }
                _ => json!({}),
            };
            (200, "application/json", body.to_string())
        })
        .await;
        let backend = Backend::unauthenticated(&server.base).unwrap();
        backend.attest_server().await.unwrap();
        let mut rt = crate::settings::web_tests::inline_runtime((1150.0, 900.0));
        rt.update(|s, _| {
            s.settings.web.browser_host_gate = true;
            let mut prefs = s.settings.shared.borrow_mut();
            prefs.bind(Some(backend.clone()));
            prefs.main_wake = Some(s.wake.clone());
            drop(prefs);
            crate::settings::web::open_section(s, crate::settings::responsive::Section::Remote);
        });
        async fn wait_for(rt: &mut Runtime<crate::State>, backend: &Backend, key: &str) {
            for _ in 0..100 {
                rt.update(|s, _| {
                    let mut prefs = s.settings.shared.borrow_mut();
                    prefs.poll();
                    prefs
                        .device_approval
                        .poll(Some(backend), None, true, &s.wake);
                    s.settings.web.poll(&mut prefs, &s.wake, true);
                });
                rt.frame(0.02);
                if rt.find(key).is_some() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            panic!("expected {key}");
        }
        wait_for(&mut rt, &backend, "device-approval-code-request-0").await;
        assert!(rt.find("remote-control-start").is_none());
        assert!(rt.find("remote-control-new-link").is_none());
        click(&mut rt, "device-approval-code-request-0");
        rt.paste("H6P3WD");
        rt.frame(0.02);
        click(&mut rt, "device-approve");
        wait_for(&mut rt, &backend, "device-approval-code-request-1").await;
        click(&mut rt, "device-refuse");
        for _ in 0..100 {
            if step.load(std::sync::atomic::Ordering::Acquire) == 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let requests = server.log.lock().unwrap();
        assert!(
            !requests
                .iter()
                .any(|(_, path, _)| path == "/api/remote-control/status")
        );
        let decisions: Vec<Value> = requests
            .iter()
            .filter(|(method, path, _)| {
                method == "POST" && path == "/api/remote-control/device-requests/decision"
            })
            .map(|(_, _, body)| serde_json::from_str(body).unwrap())
            .collect();
        assert_eq!(
            decisions,
            [
                json!({"action":"approve","id":"request-0","code":"H6P3WD"}),
                json!({"action":"refuse","id":"request-1"}),
            ]
        );
    });
}

#[test]
fn audit_prefs_approval_expired_during_decision_reports_the_refusal() {
    platform::block_on(async {
        let pending = std::sync::atomic::AtomicBool::new(true);
        let server = MockServer::start(move |method, path, _| {
            let body = match (method, path) {
                ("GET", "/api/meta") => json!({
                    "serverId":"home", "apiContract":1, "capabilities":["device-approval"]
                }),
                ("GET", "/api/remote-control/device-requests") => {
                    let request = pending.load(std::sync::atomic::Ordering::Acquire).then(|| {
                        json!({
                            "id":"a", "device":"Phone", "createdAt":"2026-12-07T03:04:05Z"
                        })
                    });
                    json!({"pending":request,"devices":[]})
                }
                ("POST", "/api/remote-control/device-requests/decision") => {
                    pending.store(false, std::sync::atomic::Ordering::Release);
                    return (
                        410,
                        "application/json",
                        json!({"code":"approval_expired"}).to_string(),
                    );
                }
                _ => json!({}),
            };
            (200, "application/json", body.to_string())
        })
        .await;
        let mut rt = new_runtime(&server.base);
        let backend = rt.state.shared.borrow().backend.clone().unwrap();
        backend.attest_server().await.unwrap();
        rt.state.shared.borrow_mut().main_wake = Some(rt.state.wake.clone());
        for visible in [true, false] {
            for _ in 0..100 {
                rt.update(|s, _| {
                    s.shared
                        .borrow_mut()
                        .device_approval
                        .poll(Some(&backend), None, true, &s.wake);
                });
                rt.frame(0.02);
                if rt.find("device-approve").is_some() == visible {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert_eq!(rt.find("device-approve").is_some(), visible);
            if visible {
                click(&mut rt, "device-approval-code-a");
                rt.paste("H6P3WD");
                rt.frame(0.02);
                click(&mut rt, "device-approve");
            }
        }
        assert!(rt.a11y_json().contains("Request expired"));
    });
}

#[test]
fn audit_prefs_approval_error_belongs_to_the_original_request() {
    platform::block_on(async {
        let next = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let changed = next.clone();
        let server = MockServer::start(move |method, path, _| {
            let body = match (method, path) {
                ("GET", "/api/meta") => json!({
                    "serverId":"home", "apiContract":1, "capabilities":["device-approval"]
                }),
                ("GET", "/api/remote-control/device-requests") => {
                    let id = if changed.load(std::sync::atomic::Ordering::Acquire) {
                        "b"
                    } else {
                        "a"
                    };
                    json!({"devices":[], "pending":{
                        "id":id, "device":"Phone", "createdAt":"2026-12-07T03:04:05Z"
                    }})
                }
                ("POST", "/api/remote-control/device-requests/decision") => {
                    return (422, "application/json", "{}".into());
                }
                _ => json!({}),
            };
            (200, "application/json", body.to_string())
        })
        .await;
        let mut rt = new_runtime(&server.base);
        let backend = rt.state.shared.borrow().backend.clone().unwrap();
        backend.attest_server().await.unwrap();
        rt.state.shared.borrow_mut().main_wake = Some(rt.state.wake.clone());
        async fn show(rt: &mut Runtime<Harness>, backend: &Backend, expected: &str) {
            for _ in 0..100 {
                rt.update(|s, _| {
                    s.shared
                        .borrow_mut()
                        .device_approval
                        .poll(Some(backend), None, true, &s.wake);
                });
                rt.frame(0.02);
                if rt.find(expected).is_some() || rt.a11y_json().contains(expected) {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            panic!("expected {expected}");
        }
        show(&mut rt, &backend, "device-approval-code-a").await;
        click(&mut rt, "device-approval-code-a");
        rt.paste("H6P3WD");
        rt.frame(0.02);
        click(&mut rt, "device-approve");
        show(&mut rt, &backend, "Incorrect code").await;
        next.store(true, std::sync::atomic::Ordering::Release);
        rt.state.shared.borrow_mut().device_approval.invalidate();
        show(&mut rt, &backend, "device-approval-code-b").await;
        assert!(!rt.a11y_json().contains("Incorrect code"));
    });
}

#[test]
fn saved_device_approval_requires_a_code_and_dispatches_to_the_saved_profile() {
    platform::block_on(async {
        let target_path = "/api/backends/family/api/remote-control/device-requests";
        let decision_path = format!("{target_path}/decision");
        let pending = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let pending_at_server = pending.clone();
        let server = MockServer::start_with_headers(
            "X-CodeNomad-Backend-Authority: rrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrr\r\n",
            move |method, path, _| {
                let result = if path == "/api/backends/family/api/meta" {
                    (200, "application/json", json!({
                        "serverId":"family-host","apiContract":1,"capabilities":["device-approval"]
                    }).to_string())
                } else if path == target_path {
                    let pending = pending_at_server.load(std::sync::atomic::Ordering::Acquire).then(|| json!({
                        "id":"req-1","device":"Android · CodeNomad","createdAt":"2026-12-07T03:04:05Z"
                    }));
                    (200, "application/json", json!({"pending":pending,"devices":[]}).to_string())
                } else if method == "POST" && path == decision_path {
                    pending_at_server.store(false, std::sync::atomic::Ordering::Release);
                    (204, "application/json", String::new())
                } else {
                    (404, "application/json", "{}".into())
                };
                std::future::ready(result)
            },
        )
        .await;
        let mut rt = new_runtime(&server.base);
        let home = rt.state.shared.borrow().backend.clone().unwrap();
        let profile = codenomad_client::settings::servers::RemoteServerProfile {
            id: "family".into(),
            name: "Family".into(),
            base_url: "https://family.opentunnel.xyz".into(),
            skip_tls_verify: false,
            tls_pin: None,
            ssh: None,
            extra: Default::default(),
        };
        let backend = codenomad_client::settings::servers::admit_profile(&home, &profile)
            .await
            .unwrap();
        rt.state.shared.borrow_mut().main_wake = Some(rt.state.wake.clone());
        let tick = |rt: &mut Runtime<Harness>| {
            rt.update(|s, _| {
                s.shared.borrow_mut().device_approval.poll(
                    Some(&backend),
                    Some("Family"),
                    true,
                    &s.wake,
                );
            });
            rt.frame(0.02);
        };
        for _ in 0..100 {
            tick(&mut rt);
            if rt.find("device-approval-code-req-1").is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(rt.a11y_json().contains("Family"));
        click(&mut rt, "device-approve");
        assert!(pending.load(std::sync::atomic::Ordering::Acquire));
        click(&mut rt, "device-approval-code-req-1");
        rt.paste("H6P3WD");
        rt.frame(0.02);
        click(&mut rt, "device-approve");
        for _ in 0..100 {
            tick(&mut rt);
            if rt.find("device-approval-code-req-1").is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let requests = server.log.lock().unwrap();
        let decisions: Vec<_> = requests
            .iter()
            .filter(|(method, path, _)| {
                method == "POST" && path.ends_with("/device-requests/decision")
            })
            .collect();
        assert_eq!(decisions.len(), 1);
        assert_eq!(decisions[0].1, format!("{target_path}/decision"));
        assert_eq!(
            serde_json::from_str::<Value>(&decisions[0].2).unwrap(),
            json!({"action":"approve","id":"req-1","code":"H6P3WD"})
        );
    });
}

#[test]
fn local_host_embeds_pending_approval_in_devices_card_and_copies_tunnel_url() {
    platform::block_on(async {
        let pending = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let server_pending = pending.clone();
        let server = MockServer::start(move |method, path, _| {
            let body = match (method, path) {
                ("GET", "/api/meta") => json!({
                    "serverId":"local-host","apiContract":1,"localRequest":true,
                    "capabilities":["remote-control","device-approval"]
                }),
                ("GET", "/api/remote-control/status") => json!({
                    "enabled":true,"state":"connected","remoteUrl":"https://demo.opentunnel.xyz",
                    "manageable":true,"pairedDevices":1,"previews":false,"directOrigins":[]
                }),
                ("GET", "/api/remote-control/devices") => json!({
                    "devices":[{
                        "id":"dev-1","name":"Phone · Safari","createdAt":"2026-12-07T03:04:05Z",
                        "lastSeenAt":"2026-12-07T03:04:05Z"
                    }]
                }),
                ("GET", "/api/remote-control/device-requests") => {
                    let req = server_pending.load(std::sync::atomic::Ordering::Acquire).then(|| {
                        json!({
                            "id":"req-local","device":"Tablet · Chrome","createdAt":"2026-12-07T03:04:05Z"
                        })
                    });
                    json!({"pending":req,"devices":[]})
                }
                ("POST", "/api/remote-control/device-requests/decision") => {
                    server_pending.store(false, std::sync::atomic::Ordering::Release);
                    return (204, "application/json", String::new());
                }
                _ => json!({}),
            };
            (200, "application/json", body.to_string())
        })
        .await;
        let mut rt = new_runtime(&server.base);
        let backend = rt.state.shared.borrow().backend.clone().unwrap();
        backend.attest_server().await.unwrap();
        rt.state.shared.borrow_mut().main_wake = Some(rt.state.wake.clone());
        let tick = |rt: &mut Runtime<Harness>| {
            rt.update(|s, _| {
                let mut prefs = s.shared.borrow_mut();
                prefs.poll();
                prefs
                    .device_approval
                    .poll(Some(&backend), None, true, &s.wake);
                s.remote.poll(&prefs, &s.wake);
            });
            rt.frame(0.02);
        };
        for _ in 0..100 {
            tick(&mut rt);
            if rt.find("remote-control-copy-url").is_some()
                && rt.find("device-approval-code-req-local").is_some()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(rt.find("remote-control-copy-url").is_some());
        assert!(rt.find("device-approval-code-req-local").is_some());
        let a11y = rt.a11y_json();
        let heading =
            crate::strings::with_locale("en", || crate::strings::t("remoteControl.devices.title"));
        assert_eq!(a11y.matches(heading).count(), 1);
        click(&mut rt, "device-approval-code-req-local");
        rt.paste("H6P3WD");
        rt.frame(0.02);
        click(&mut rt, "device-approve");
        for _ in 0..100 {
            tick(&mut rt);
            if rt.find("device-approval-code-req-local").is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(rt.find("device-approval-code-req-local").is_none());
        assert_eq!(rt.a11y_json().matches(heading).count(), 1);
    });
}
