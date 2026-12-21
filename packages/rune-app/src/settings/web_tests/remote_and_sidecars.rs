use super::super::{responsive::Section, web::open_section};
use super::{click_key, inline_runtime};

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn inline_panel_remote_https_loads_remote_control_and_opencode_and_hides_host_only_logs() {
    use codenomad_client::bounded;
    use std::time::Duration;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
        time::timeout,
    };

    let (listener, addr) = crate::platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        (listener, addr)
    });
    let base = format!("http://{addr}/");
    let backend = crate::backend::Backend::unauthenticated(&base).unwrap();

    let (seen_tx, seen_rx) = bounded(16);
    crate::platform::spawn(async move {
        while let Ok(Ok((mut socket, _))) = timeout(Duration::from_secs(3), listener.accept()).await
        {
            let mut buf = vec![0u8; 4096];
            let Ok(Ok(n)) = timeout(Duration::from_secs(2), socket.read(&mut buf)).await else {
                continue;
            };
            if n == 0 {
                continue;
            }
            let text = String::from_utf8_lossy(&buf[..n]);
            let first = text.lines().next().unwrap_or_default().to_owned();
            let _ = seen_tx.try_send(first.clone());
            let body = if first.starts_with("GET /api/meta ") {
                serde_json::json!({"localRequest": false, "capabilities": []})
            } else if first.starts_with("GET /api/remote-control/status ") {
                serde_json::json!({
                    "enabled": false,
                    "manageable": false,
                    "disabledByAdministrator": false,
                    "addresses": [],
                    "listeningMode": "local"
                })
            } else if first.starts_with("GET /api/opencode/update ") {
                serde_json::json!({
                    "state": "ready",
                    "serviceState": "ready",
                    "currentVersion": "1.2.3",
                    "latestVersion": "1.2.3"
                })
            } else if first.starts_with("GET /api/storage/config/ui") {
                serde_json::json!({"settings": {"locale": "en"}})
            } else if first.starts_with("GET /api/storage/state/ui") {
                serde_json::json!({"appearancePreferences": {"mode": "dark"}})
            } else {
                serde_json::json!({})
            };
            let payload = body.to_string();
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                payload.len(),
                payload
            );
            let _ = socket.write_all(reply.as_bytes()).await;
        }
    });

    let mut rt = inline_runtime((411.0, 890.0));
    rt.state.settings.shared.borrow_mut().bind(Some(backend));

    // Open Remote Control while server reports localRequest=false.
    rt.update(|s, _| open_section(s, Section::Remote));
    rt.frame(0.02);
    assert_eq!(rt.state.settings.web.section, Section::Remote);

    let mut saw_meta = false;
    let mut saw_remote_status = false;
    for _ in 0..80 {
        rt.update(|s, _| {
            let mut prefs = s.settings.shared.borrow_mut();
            let _ = prefs.poll();
            let _ = s.settings.web.poll(&mut prefs, &s.wake, true);
        });
        while let Ok(req) = seen_rx.try_recv() {
            if req.starts_with("GET /api/meta ") {
                saw_meta = true;
            } else if req.starts_with("GET /api/remote-control/status ") {
                saw_remote_status = true;
            }
        }
        if saw_meta && saw_remote_status {
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    rt.frame(0.02);
    assert!(saw_meta, "must fetch /api/meta");
    assert!(
        saw_remote_status,
        "remote Android connection must poll /api/remote-control/status even with localRequest=false"
    );
    assert_eq!(
        rt.state.settings.web.section,
        Section::Remote,
        "Section::Remote must stay open after meta resolves localRequest=false"
    );

    // Switch to OpenCode on the same remote connection: status loads and renders version,
    // while host-only logs stay hidden.
    rt.update(|s, _| open_section(s, Section::OpenCode));
    rt.frame(0.02);
    assert_eq!(rt.state.settings.web.section, Section::OpenCode);
    let mut saw_opencode_update = false;
    let mut rendered_version = false;
    for _ in 0..80 {
        rt.update(|s, _| {
            let mut prefs = s.settings.shared.borrow_mut();
            let _ = prefs.poll();
            let _ = s.settings.web.poll(&mut prefs, &s.wake, true);
        });
        while let Ok(req) = seen_rx.try_recv() {
            if req.starts_with("GET /api/opencode/update ") {
                saw_opencode_update = true;
            }
        }
        rt.frame(0.02);
        if rt.accessibility_json().to_string().contains("1.2.3") {
            rendered_version = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    assert!(
        saw_opencode_update,
        "remote Android connection must poll /api/opencode/update even with localRequest=false"
    );
    assert!(
        rendered_version,
        "settled OpenCode status must render the loaded version rather than an error"
    );
    assert_eq!(rt.state.settings.web.section, Section::OpenCode);
    assert!(
        rt.find("opencode-logs-open").is_none(),
        "host-only /api/opencode/logs trigger must stay hidden when localRequest=false"
    );

    // Info's Remote shortcut button must also navigate to Section::Remote when localRequest=false.
    rt.update(|s, _| open_section(s, Section::Info));
    rt.frame(0.02);
    assert_eq!(rt.state.settings.web.section, Section::Info);
    if let Some((x, y)) = rt.find("info") {
        for _ in 0..8 {
            rt.wheel(x, y, -160.0);
            rt.frame(0.02);
        }
    }
    click_key(&mut rt, "info-open-remote");
    assert_eq!(
        rt.state.settings.web.section,
        Section::Remote,
        "Info's Remote shortcut must open Section::Remote on remote HTTPS connections"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn sidecar_open_uses_listing_backend_and_rejects_stale_binding_epoch() {
    use codenomad_client::sidecars::{PrefixMode, SideCar, SideCarStatus};
    use std::time::Duration;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
        time::timeout,
    };

    let (listener, addr) = crate::platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        (listener, addr)
    });
    crate::platform::spawn(async move {
        let meta = r#"{"serverId":"srv-home","apiContract":1,"serverVersion":"1.2.0-dev","capabilities":["sidecars"],"localRequest":true}"#;
        while let Ok(Ok((mut socket, _))) = timeout(Duration::from_secs(3), listener.accept()).await
        {
            let mut buf = vec![0u8; 4096];
            let Ok(Ok(n)) = timeout(Duration::from_secs(2), socket.read(&mut buf)).await else {
                continue;
            };
            if n == 0 {
                continue;
            }
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                meta.len(),
                meta
            );
            let _ = socket.write_all(reply.as_bytes()).await;
        }
    });

    let home = crate::backend::Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
    crate::platform::block_on(home.attest_server()).expect("home server attestation must succeed");
    let saved = crate::backend::Backend::unauthenticated("http://127.0.0.1:4102/").unwrap();

    let mut rt = inline_runtime((411.0, 890.0));
    // Mount an actual launcher browsing competing saved server B while Settings stays bound to A.
    let mut launcher = crate::launcher::Launcher::fixture();
    launcher.connection = Some(saved.clone());
    rt.state.screen = crate::Screen::Launcher(Box::new(launcher));
    rt.state
        .settings
        .shared
        .borrow_mut()
        .bind(Some(home.clone()));

    let sidecar = SideCar {
        id: "docs".into(),
        name: "Docs".into(),
        port: 4000,
        insecure: true,
        prefix_mode: PrefixMode::Preserve,
        status: SideCarStatus::Running,
        created_at: "t".into(),
        updated_at: "t".into(),
    };
    rt.state
        .settings
        .shared
        .borrow_mut()
        .sidecars
        .seed_for_test_with_owner(&home.client_id, vec![sidecar.clone()]);

    // Open SideCars, let host support confirm `sidecars_allowed`, and click Open Preview for server A.
    rt.update(|s, _| open_section(s, Section::SideCars));
    for _ in 0..40 {
        rt.update(|s, _| {
            let mut prefs = s.settings.shared.borrow_mut();
            s.settings.web.poll(&mut prefs, &s.wake, true);
        });
        if rt
            .state
            .settings
            .web
            .sidecars_allowed(&rt.state.settings.shared.borrow())
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        rt.state
            .settings
            .web
            .sidecars_allowed(&rt.state.settings.shared.borrow()),
        "home server meta must confirm sidecars_allowed"
    );
    rt.frame(0.02);
    click_key(&mut rt, "sidecar-open-preview-docs");
    rt.update(|s, tx| {
        let (opened_sidecar, opened_backend) = super::super::take_pending_sidecar_open(s)
            .expect("matching home backend must be accepted");
        assert_eq!(opened_backend.base, home.base);
        crate::preview::open_sidecar_with_backend(s, opened_sidecar, opened_backend, tx);
    });
    let (opened_base, opened_url) = crate::preview::active_sidecar_backend_and_url(&rt.state)
        .expect("SideCar preview must be active");
    assert_eq!(opened_base, home.base);
    assert!(
        !opened_url.contains("4102"),
        "opened preview URL `{opened_url}` must never target competing saved server B"
    );

    // SideCar SSE events from competing server B with the same ID must NOT overwrite or close A's preview.
    let foreign_update = SideCar {
        name: "Foreign Docs".into(),
        ..sidecar.clone()
    };
    rt.update(|s, _| {
        crate::preview::on_sidecar_updated(s, Some(&saved.client_id), &foreign_update);
        crate::preview::on_sidecar_removed(s, Some(&saved.client_id), "docs");
    });
    assert!(
        crate::preview::is_active_sidecar(&rt.state),
        "foreign backend SidecarRemoved must not close home server A's preview"
    );
    // Matching backend A's SidecarRemoved closes the preview.
    rt.update(|s, _| {
        crate::preview::on_sidecar_removed(s, Some(&home.client_id), "docs");
    });
    assert!(
        !crate::preview::is_active_sidecar(&rt.state),
        "owning backend SidecarRemoved must close its preview"
    );

    // Stale binding epoch is rejected without opening a preview.
    let epoch = rt.state.settings.shared.borrow().binding_epoch();
    let home_owner = super::super::ServerOwner::from_backend(&home);
    rt.state.settings.shared.borrow_mut().sidecars.request_open(
        super::super::sidecars::PendingSideCarOpen {
            sidecar: sidecar.clone(),
            backend: home.clone(),
            owner: home_owner.clone(),
            binding_epoch: epoch.wrapping_add(1),
            drop_generation: home.client.drop_generation(),
            stream_drop_epoch: home.client.stream_drop_epoch(),
        },
        None,
    );
    rt.update(|s, _| {
        assert!(
            super::super::take_pending_sidecar_open(s).is_none(),
            "stale binding epoch must be rejected"
        );
    });

    // Stale transport drop generation is also rejected without opening a preview.
    rt.state.settings.shared.borrow_mut().sidecars.request_open(
        super::super::sidecars::PendingSideCarOpen {
            sidecar: sidecar.clone(),
            backend: home.clone(),
            owner: home_owner,
            binding_epoch: epoch,
            drop_generation: home.client.drop_generation().wrapping_add(1),
            stream_drop_epoch: home.client.stream_drop_epoch(),
        },
        None,
    );
    rt.update(|s, _| {
        assert!(
            super::super::take_pending_sidecar_open(s).is_none(),
            "unverified transport generation must be rejected"
        );
    });

    // Mismatched backend owner is also rejected.
    let saved_owner = super::super::ServerOwner::from_backend(&saved);
    rt.state.settings.shared.borrow_mut().sidecars.request_open(
        super::super::sidecars::PendingSideCarOpen {
            sidecar: sidecar.clone(),
            backend: saved.clone(),
            owner: saved_owner,
            binding_epoch: epoch,
            drop_generation: saved.client.drop_generation(),
            stream_drop_epoch: saved.client.stream_drop_epoch(),
        },
        None,
    );
    rt.update(|s, _| {
        assert!(
            super::super::take_pending_sidecar_open(s).is_none(),
            "foreign backend SideCar intent must be rejected"
        );
    });

    // Removing the SideCar row before consumption must reject the queued open intent.
    rt.state.settings.shared.borrow_mut().sidecars.request_open(
        super::super::sidecars::PendingSideCarOpen {
            sidecar,
            backend: home.clone(),
            owner: super::super::ServerOwner::from_backend(&home),
            binding_epoch: epoch,
            drop_generation: home.client.drop_generation(),
            stream_drop_epoch: home.client.stream_drop_epoch(),
        },
        None,
    );
    rt.state.settings.shared.borrow_mut().sidecars.apply_event(
        codenomad_client::transport::WorkspaceEvent::SidecarRemoved { id: "docs".into() },
    );
    rt.update(|s, _| {
        assert!(
            super::super::take_pending_sidecar_open(s).is_none(),
            "removed SideCar row must not open a stale preview"
        );
    });
}
