use super::{
    responsive::{SECTION_PICKER_TRIGGER_KEY, Section},
    web::{
        entry, finish_server_open, open, open_info, open_notifications, open_opencode,
        open_providers, open_remote, open_sidecars, pairing_required, view,
    },
};
use crate::State;
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use rune_theme_codenomad::layout;

pub(super) fn inline_runtime(size: (f32, f32)) -> Runtime<State> {
    let mut state = crate::init();
    state.window_size = [size.0, size.1];
    {
        let mut prefs = state.settings.shared.borrow_mut();
        prefs.fixture();
        prefs.fixture_locale("en");
    }
    let mut rt = Runtime::new(
        state,
        |s, cx| {
            s.settings.web.commit_palette(
                &s.settings.shared,
                cx.system_dark(),
                !pairing_required(s),
            );
            let prefs = s.settings.shared.borrow();
            let more = cx.system_increased_contrast();
            let include_preview = s.settings.web.shown() && !pairing_required(s);
            crate::settings::appearance::render_with(cx, &prefs, more, include_preview, |cx| {
                let body = layout::action_row().child(entry(s, cx.touch_controls(), false));
                #[cfg(not(target_arch = "wasm32"))]
                let overlays: Vec<_> = crate::chat::authentication::dialog(s).into_iter().collect();
                #[cfg(target_arch = "wasm32")]
                let overlays = Vec::new();
                layout::safe_area(
                    cx,
                    layout::with_overlays(
                        layout::web_root(body, view(s, &prefs, more, cx), 0.0),
                        overlays,
                    ),
                )
            })
        },
        size,
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.frame(0.02);
    rt
}

fn click_key(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt
        .find(key)
        .unwrap_or_else(|| panic!("expected element key `{key}` to be mounted"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    rt.frame(0.02);
}

fn press_escape(rt: &mut Runtime<State>) {
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(0.02);
    rt.frame(0.02);
}

fn bounds_by_key(tree: &serde_json::Value, key: &str) -> [f64; 4] {
    fn find<'a>(node: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
        if node.get("key").and_then(|v| v.as_str()) == Some(key) {
            return Some(node);
        }
        node.get("children")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
            .find_map(|child| find(child, key))
    }
    let node = find(tree, key).unwrap_or_else(|| panic!("missing key `{key}` in a11y tree"));
    let rect = node
        .get("bounds")
        .and_then(|v| v.as_array())
        .expect("bounds array");
    [
        rect[0].as_f64().unwrap(),
        rect[1].as_f64().unwrap(),
        rect[2].as_f64().unwrap(),
        rect[3].as_f64().unwrap(),
    ]
}

#[test]
fn inline_panel_opens_switches_sections_and_dismisses_in_order_on_back_escape() {
    let mut rt = inline_runtime((411.0, 890.0));
    assert!(!rt.state.settings.web.shown());
    assert!(!crate::settings::blocks_shell_shortcuts(&rt.state));
    assert!(rt.find("embedded-preferences").is_none());

    // Clicking the Settings action button opens the inline mobile panel.
    click_key(&mut rt, "open-preferences");
    assert!(rt.state.settings.web.shown());
    assert!(crate::settings::blocks_shell_shortcuts(&rt.state));
    assert_eq!(rt.state.settings.web.section, Section::General);
    assert!(rt.find("embedded-preferences").is_some());
    assert!(rt.find("settings-compact-bar").is_some());
    assert!(rt.find("general").is_some());

    // Opening the compact section picker and pressing Back/Escape closes only the picker.
    click_key(&mut rt, SECTION_PICKER_TRIGGER_KEY);
    assert!(rt.state.settings.web.narrow.picker_open());
    assert!(rt.find("settings-section-picker-list").is_some());
    press_escape(&mut rt);
    assert!(!rt.state.settings.web.narrow.picker_open());
    assert!(rt.state.settings.web.shown());
    assert!(rt.find("embedded-preferences").is_some());

    // Selecting Info via the compact picker (scrolling down to the bottom item) switches
    // directly to Info and closes the picker.
    click_key(&mut rt, SECTION_PICKER_TRIGGER_KEY);
    if let Some((px, py)) = rt.find("settings-section-picker-popover") {
        for _ in 0..8 {
            rt.wheel(px, py, -120.0);
            rt.frame(0.02);
        }
    }
    click_key(&mut rt, "settings-info");
    assert!(!rt.state.settings.web.narrow.picker_open());
    assert_eq!(rt.state.settings.web.section, Section::Info);
    assert!(rt.find("info").is_some());

    // Pressing Back/Escape with no nested overlay closes the inline Settings panel.
    press_escape(&mut rt);
    assert!(!rt.state.settings.web.shown());
    assert!(!crate::settings::blocks_shell_shortcuts(&rt.state));
    assert!(rt.find("embedded-preferences").is_none());

    // Direct entrypoints open the inline panel at each requested section.
    rt.update(|s, _| open_notifications(s));
    rt.frame(0.02);
    assert!(rt.state.settings.web.shown());
    assert_eq!(rt.state.settings.web.section, Section::Notifications);
    assert!(rt.find("notifications").is_some());

    rt.update(|s, _| open_providers(s));
    rt.frame(0.02);
    assert_eq!(rt.state.settings.web.section, Section::Providers);
    assert!(rt.find("providers").is_some());

    rt.update(|s, _| open_sidecars(s));
    rt.frame(0.02);
    assert_eq!(rt.state.settings.web.section, Section::SideCars);
    assert!(rt.find("sidecars").is_some());

    rt.update(|s, _| open_info(s));
    rt.frame(0.02);
    assert_eq!(rt.state.settings.web.section, Section::Info);
    assert!(rt.find("info").is_some());

    rt.update(|s, _| open_remote(s));
    rt.frame(0.02);
    assert!(rt.state.settings.web.shown());
    #[cfg(not(target_arch = "wasm32"))]
    assert_eq!(rt.state.settings.web.section, Section::Remote);
    #[cfg(target_arch = "wasm32")]
    assert_eq!(rt.state.settings.web.section, Section::General);

    rt.update(|s, _| open_opencode(s));
    rt.frame(0.02);
    assert!(rt.state.settings.web.shown());
    #[cfg(not(target_arch = "wasm32"))]
    assert_eq!(rt.state.settings.web.section, Section::OpenCode);
    #[cfg(target_arch = "wasm32")]
    assert_eq!(rt.state.settings.web.section, Section::General);

    // Clicking the compact close button dismisses the inline panel.
    click_key(&mut rt, "settings-close");
    assert!(!rt.state.settings.web.shown());
    assert!(rt.find("embedded-preferences").is_none());

    // Reopening and finishing a saved-server open closes the inline panel.
    rt.update(|s, _| open(s));
    rt.frame(0.02);
    assert!(rt.state.settings.web.shown());
    rt.update(|s, _| finish_server_open(s));
    rt.frame(0.02);
    assert!(!rt.state.settings.web.shown());
}

#[test]
fn inline_panel_dirty_palette_guard_protects_edits_on_section_switch_and_back_escape() {
    let mut rt = inline_runtime((411.0, 890.0));
    rt.update(|s, _| open(s));
    rt.frame(0.02);
    assert_eq!(rt.state.settings.web.section, Section::General);

    // Create an unsaved palette draft.
    click_key(&mut rt, "palette-new");
    assert!(rt.state.settings.web.general.dirty());

    // Switching section while dirty prompts discard confirmation instead of losing edits.
    rt.update(|s, _| open_info(s));
    rt.frame(0.02);
    assert_eq!(rt.state.settings.web.section, Section::General);
    assert_eq!(rt.state.settings.web.pending_section, Some(Section::Info));
    assert!(rt.find("file-decision-cancel").is_some());
    assert!(rt.find("file-decision-confirm").is_some());

    // Pressing Back/Escape dismisses the section-switch confirmation and preserves the draft.
    press_escape(&mut rt);
    assert!(rt.state.settings.web.shown());
    assert!(rt.state.settings.web.pending_section.is_none());
    assert!(rt.state.settings.web.general.dirty());

    // Pressing Back/Escape again while dirty asks to confirm closing instead of discarding.
    press_escape(&mut rt);
    assert!(rt.state.settings.web.shown());
    assert!(rt.state.settings.web.confirm_palette_close);
    assert!(rt.find("file-decision-confirm").is_some());

    // Confirming discard clears the draft and closes Settings cleanly.
    click_key(&mut rt, "file-decision-confirm");
    assert!(!rt.state.settings.web.shown());
    assert!(!rt.state.settings.web.general.dirty());
    assert!(rt.find("embedded-preferences").is_none());
}

#[test]
fn inline_panel_touch_targets_and_poll_lifecycle_work_without_separate_window() {
    let mut rt = inline_runtime((411.0, 890.0));
    rt.set_touch_controls(true);
    rt.update(|s, _| open_info(s));
    rt.frame(1.0);
    rt.frame(2.0);
    rt.frame(3.0);

    assert!(!pairing_required(&rt.state));
    let tree = rt.accessibility_json();
    let bar = bounds_by_key(&tree, "settings-compact-bar");
    let close_btn = bounds_by_key(&tree, "settings-close");
    assert!(
        bar[3] >= 56.0,
        "compact bar height {} must meet touch header sizing (full bounds: {bar:?})",
        bar[3]
    );
    assert!(
        close_btn[2] >= 44.0 && close_btn[3] >= 44.0,
        "close button bounds {close_btn:?} must be 44pt touch-sized"
    );

    // Polling lifecycle (poll, poll_stats, poll_window_actions) runs cleanly without a native window.
    rt.update(|s, tx| {
        let paired = !pairing_required(s);
        let mut prefs = s.settings.shared.borrow_mut();
        let _ = s.settings.web.poll(&mut prefs, &s.wake, paired);
        let _ = s
            .settings
            .web
            .poll_stats(&mut prefs, &s.wake, paired, 1.0, tx);
        let _ = s
            .settings
            .web
            .poll_window_actions(&prefs, false, paired, tx);
    });
    rt.frame(0.02);
    assert!(rt.state.settings.web.shown());
    assert!(rt.find("info-update-refresh").is_some());
}

#[test]
fn inline_panel_landscape_phone_keeps_compact_touch_navigation_above_600pt() {
    let mut rt = inline_runtime((890.0, 411.0));
    rt.state.shell.touch_override = true;
    rt.set_touch_controls(true);
    rt.update(|s, _| open(s));
    rt.frame(0.02);
    rt.frame(0.02);

    assert!(rt.state.settings.web.shown());
    assert!(rt.state.settings.web.narrow.is_narrow());
    assert!(rt.find("settings-compact-bar").is_some());
    assert!(rt.find(SECTION_PICKER_TRIGGER_KEY).is_some());

    // Opening the picker on a wide landscape phone still works and switches sections.
    click_key(&mut rt, SECTION_PICKER_TRIGGER_KEY);
    assert!(rt.state.settings.web.narrow.picker_open());
    assert!(rt.find("settings-section-picker-list").is_some());

    // First Back/Escape closes only the picker; second closes the panel.
    press_escape(&mut rt);
    assert!(!rt.state.settings.web.narrow.picker_open());
    assert!(rt.state.settings.web.shown());

    click_key(&mut rt, SECTION_PICKER_TRIGGER_KEY);
    click_key(&mut rt, "settings-notifications");
    assert_eq!(rt.state.settings.web.section, Section::Notifications);
    assert!(!rt.state.settings.web.narrow.picker_open());

    press_escape(&mut rt);
    assert!(!rt.state.settings.web.shown());
}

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
    rt.update(|s, _| open_remote(s));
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
    rt.update(|s, _| open_opencode(s));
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
    rt.update(|s, _| open_info(s));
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
    rt.update(|s, _| open_sidecars(s));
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
        let (opened_sidecar, opened_backend) =
            super::take_pending_sidecar_open(s).expect("matching home backend must be accepted");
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
    let home_owner = super::ServerOwner::from_backend(&home);
    rt.state.settings.shared.borrow_mut().sidecars.request_open(
        super::sidecars::PendingSideCarOpen {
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
            super::take_pending_sidecar_open(s).is_none(),
            "stale binding epoch must be rejected"
        );
    });

    // Stale transport drop generation is also rejected without opening a preview.
    rt.state.settings.shared.borrow_mut().sidecars.request_open(
        super::sidecars::PendingSideCarOpen {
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
            super::take_pending_sidecar_open(s).is_none(),
            "unverified transport generation must be rejected"
        );
    });

    // Mismatched backend owner is also rejected.
    let saved_owner = super::ServerOwner::from_backend(&saved);
    rt.state.settings.shared.borrow_mut().sidecars.request_open(
        super::sidecars::PendingSideCarOpen {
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
            super::take_pending_sidecar_open(s).is_none(),
            "foreign backend SideCar intent must be rejected"
        );
    });

    // Removing the SideCar row before consumption must reject the queued open intent.
    rt.state.settings.shared.borrow_mut().sidecars.request_open(
        super::sidecars::PendingSideCarOpen {
            sidecar,
            backend: home.clone(),
            owner: super::ServerOwner::from_backend(&home),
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
            super::take_pending_sidecar_open(s).is_none(),
            "removed SideCar row must not open a stale preview"
        );
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn inline_panel_close_drains_pending_writes_without_blocking_ui_and_warns_only_on_unconfirmed_save()
{
    use codenomad_client::bounded;
    use std::time::Duration;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
        time::timeout,
    };

    for saved in [false, true] {
        let (listener, addr) = crate::platform::block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            (listener, addr)
        });
        let base = format!("http://{addr}/");
        let backend = crate::backend::Backend::unauthenticated(&base).unwrap();

        let (release_tx, release_rx) = bounded(1);
        let (done_tx, done_rx) = bounded(1);
        crate::platform::spawn(async move {
            let mut handled_patch = false;
            while let Ok(Ok((mut socket, _))) =
                timeout(Duration::from_secs(3), listener.accept()).await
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
                if first.starts_with("PATCH /api/storage/config/ui") {
                    handled_patch = true;
                    let _ = timeout(Duration::from_secs(3), release_rx.recv()).await;
                    if saved {
                        let payload = r#"{"settings":{"locale":"he"}}"#;
                        let reply = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            payload.len(),
                            payload
                        );
                        let _ = socket.write_all(reply.as_bytes()).await;
                        let _ = done_tx.send(()).await;
                        break;
                    } else {
                        drop(socket);
                    }
                } else if first.starts_with("GET /api/storage/config/ui") {
                    let payload = r#"{"settings":{"locale":"en"}}"#;
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        payload.len(),
                        payload
                    );
                    let _ = socket.write_all(reply.as_bytes()).await;
                    if handled_patch {
                        let _ = done_tx.send(()).await;
                        break;
                    }
                } else {
                    let payload = if first.starts_with("GET /api/storage/state/ui") {
                        r#"{"appearancePreferences":{"mode":"dark"}}"#
                    } else {
                        r#"{"localRequest":false,"capabilities":[]}"#
                    };
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        payload.len(),
                        payload
                    );
                    let _ = socket.write_all(reply.as_bytes()).await;
                }
            }
        });

        let mut rt = inline_runtime((411.0, 890.0));
        rt.state.settings.shared.borrow_mut().bind(Some(backend));
        for _ in 0..80 {
            rt.update(|s, _| {
                let _ = s.settings.shared.borrow_mut().poll();
            });
            if rt.state.settings.shared.borrow().locale_ready()
                && rt.state.settings.shared.borrow().palette_ready()
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }

        rt.update(|s, _| open(s));
        rt.frame(0.02);
        rt.state.settings.shared.borrow_mut().set_locale("he");

        // Clicking close starts the non-blocking drain and mounts the non-editable closing overlay
        // while the PATCH is still held open on the server (no UI-thread blocking / ANR).
        click_key(&mut rt, "settings-close");
        assert!(
            rt.state.settings.web.closing_drain.is_some(),
            "close must begin an asynchronous drain while the write is in flight"
        );
        assert!(rt.find("settings-closing-drain-status").is_some());
        assert!(rt.state.settings.web.shown());
        assert!(done_rx.try_recv().is_err());

        // A second Back/Escape while a healthy write is still settling is idempotent and never
        // aborts the drain or flashes a premature save-failure warning.
        press_escape(&mut rt);
        assert!(rt.state.settings.web.closing_drain.is_some());
        assert!(!rt.state.settings.web.save_warning);

        // Release the held HTTP response and drive settlement via the single drain poll path.
        assert!(release_tx.try_send(()).is_ok());
        for _ in 0..100 {
            rt.update(|s, _| {
                let mut prefs = s.settings.shared.borrow_mut();
                let _ = s.settings.web.poll(&mut prefs, &s.wake, true);
            });
            rt.frame(0.02);
            if rt.state.settings.web.closing_drain.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        assert!(
            done_rx.try_recv().is_ok(),
            "drain must settle the in-flight preference write (saved={saved})"
        );
        if saved {
            assert!(!rt.state.settings.web.shown());
            assert!(!rt.state.settings.web.save_warning);
            assert_eq!(rt.state.settings.shared.borrow().locale(), Some("he"));
        } else {
            assert!(
                rt.state.settings.web.shown(),
                "unconfirmed save must keep Settings open to show the warning"
            );
            assert!(rt.state.settings.web.save_warning);
            assert!(rt.find("settings-save-warning-ok").is_some());
            click_key(&mut rt, "settings-save-warning-ok");
            assert!(!rt.state.settings.web.shown());
            assert!(!rt.state.settings.web.save_warning);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn inline_panel_suspends_during_launcher_auth_recovery_and_preserves_dirty_draft() {
    let mut rt = inline_runtime((411.0, 890.0));
    rt.state.screen = crate::Screen::Launcher(Box::new(crate::launcher::Launcher::fixture()));
    rt.update(|s, _| open(s));
    rt.frame(0.02);
    click_key(&mut rt, "palette-new");
    assert!(rt.state.settings.web.shown());
    assert!(rt.state.settings.web.general.dirty());
    assert!(rt.find("embedded-preferences").is_some());

    // Launcher session expiry suspends the modal so sign-in underneath receives focus,
    // without closing Settings or discarding its unsaved palette draft.
    rt.update(|s, _| {
        s.screen
            .launcher_mut()
            .expect("launcher active")
            .authentication_required = true;
        let paired = !pairing_required(s);
        let mut prefs = s.settings.shared.borrow_mut();
        let _ = s.settings.web.poll(&mut prefs, &s.wake, paired);
    });
    rt.frame(0.02);
    assert!(pairing_required(&rt.state));
    assert!(rt.find("embedded-preferences").is_none());
    assert!(rt.state.settings.web.shown());
    assert!(rt.state.settings.web.general.dirty());

    // Once sign-in succeeds, Settings returns with the unsaved draft intact.
    rt.update(|s, _| {
        s.screen
            .launcher_mut()
            .expect("launcher active")
            .authentication_required = false;
    });
    rt.frame(0.02);
    assert!(!pairing_required(&rt.state));
    assert!(rt.find("embedded-preferences").is_some());
    assert!(rt.state.settings.web.general.dirty());
}

#[test]
fn inline_panel_finish_server_or_sidecar_open_guards_dirty_drafts() {
    let mut rt = inline_runtime((411.0, 890.0));
    rt.update(|s, _| open(s));
    rt.frame(0.02);
    click_key(&mut rt, "palette-new");
    assert!(rt.state.settings.web.general.dirty());

    // Opening a SideCar or saved server while dirty prompts discard confirmation instead of
    // silently dropping the unsaved palette draft.
    rt.update(|s, _| finish_server_open(s));
    rt.frame(0.02);
    assert!(rt.state.settings.web.shown());
    assert!(rt.state.settings.web.confirm_palette_close);
    assert!(rt.find("file-decision-confirm").is_some());

    click_key(&mut rt, "file-decision-confirm");
    assert!(!rt.state.settings.web.shown());
    assert!(!rt.state.settings.web.general.dirty());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn inline_panel_allows_direct_auth_recovery_above_settings_without_losing_draft() {
    let mut rt = inline_runtime((411.0, 890.0));
    rt.update(|s, _| open(s));
    rt.frame(0.02);
    click_key(&mut rt, "palette-new");
    assert!(rt.state.settings.web.shown());
    assert!(rt.state.settings.web.general.dirty());

    // Direct sign-in recovery appears above the open Settings modal without discarding drafts.
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    rt.update(move |s, _| {
        crate::chat::authentication::expired(
            s,
            codenomad_client::transport::Authentication {
                backend,
                confirmed: true,
            },
        );
    });
    rt.frame(0.02);

    assert!(rt.state.settings.web.shown());
    assert!(rt.state.settings.web.general.dirty());
    assert!(rt.find("embedded-preferences").is_some());
    assert!(rt.find("direct-recovery-dialog").is_some());
    let elements = rt.elements();
    let settings_idx = elements
        .iter()
        .position(|n| n.key.as_deref() == Some("embedded-preferences"))
        .expect("embedded-preferences mounted");
    let auth_idx = elements
        .iter()
        .position(|n| n.key.as_deref() == Some("direct-recovery-dialog"))
        .expect("direct-recovery-dialog mounted");
    assert!(
        auth_idx > settings_idx,
        "direct-recovery-dialog ({auth_idx}) must render above embedded-preferences ({settings_idx})"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn voice_auth_suspension_clears_keys_and_implicit_url_pins_while_keeping_explicit_drafts() {
    let mut rt = inline_runtime((411.0, 890.0));
    let mut launcher = crate::launcher::Launcher::fixture();
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    launcher.connection = Some(backend.clone());
    rt.state.screen = crate::screen::Screen::Launcher(Box::new(launcher));
    rt.state.settings.shared.borrow_mut().bind(Some(backend));
    rt.update(|s, _| open(s));
    rt.frame(0.02);

    // Seed an unedited server-synced `shared_base_url`, an explicit non-secret edit (`tts_voice`),
    // an API key that creates an implicit pin on `shared_base_url`, and an explicitly edited
    // `stt_base_url`.
    {
        let mut prefs = rt.state.settings.shared.borrow_mut();
        prefs.fixture_server(serde_json::json!({
            "speech": {
                "baseUrl": "https://old.example/v1",
                "ttsVoice": "alloy"
            }
        }));
        rt.state
            .settings
            .web
            .speech
            .poll(&mut prefs, &rt.state.wake, true);
    }
    {
        let speech = &mut rt.state.settings.web.speech;
        assert_eq!(
            speech.drafts.shared_base_url.edit.text,
            "https://old.example/v1"
        );
        speech.drafts.tts_voice.edit = rune::TextEdit::new("nova");
        speech
            .drafts
            .on_text_change(super::speech::TextField::TtsVoice);
        speech.drafts.shared_key.edit = rune::TextEdit::new("sk-secret-token");
        speech
            .drafts
            .on_key_change(super::speech::Direction::Shared);
        speech.drafts.stt_base_url.edit = rune::TextEdit::new("https://custom-stt.example/v1");
        speech
            .drafts
            .on_text_change(super::speech::TextField::SttBaseUrl);
    }

    // Trigger launcher authentication recovery (`!paired`).
    rt.update(|s, _| {
        if let Some(l) = s.screen.launcher_mut() {
            l.authentication_required = true;
        }
        let paired = !pairing_required(s);
        assert!(!paired);
        let mut prefs = s.settings.shared.borrow_mut();
        s.settings.web.poll(&mut prefs, &s.wake, paired);
    });

    assert!(
        rt.state
            .settings
            .web
            .speech
            .drafts
            .shared_key
            .edit
            .text
            .is_empty(),
        "API key draft must be cleared on auth suspension"
    );
    assert_eq!(
        rt.state.settings.web.speech.drafts.tts_voice.edit.text, "nova",
        "explicit non-secret voice draft must survive auth suspension"
    );
    assert_eq!(
        rt.state.settings.web.speech.drafts.stt_base_url.edit.text, "https://custom-stt.example/v1",
        "explicitly edited base URL must survive auth suspension"
    );

    // After re-auth with a new server base URL, the unedited `shared_base_url` must sync to the
    // new URL instead of remaining pinned to the old endpoint.
    rt.update(|s, _| {
        if let Some(l) = s.screen.launcher_mut() {
            l.authentication_required = false;
        }
        let mut prefs = s.settings.shared.borrow_mut();
        prefs.fixture_server(serde_json::json!({
            "speech": {
                "baseUrl": "https://new.example/v1",
                "ttsVoice": "alloy"
            }
        }));
        s.settings.web.poll(&mut prefs, &s.wake, true);
    });
    assert_eq!(
        rt.state
            .settings
            .web
            .speech
            .drafts
            .shared_base_url
            .edit
            .text,
        "https://new.example/v1",
        "implicit URL pin must be released on auth suspension so unedited URL tracks server state"
    );
    assert_eq!(
        rt.state.settings.web.speech.drafts.tts_voice.edit.text, "nova",
        "explicit non-secret voice draft must survive re-auth"
    );
    assert_eq!(
        rt.state.settings.web.speech.drafts.stt_base_url.edit.text, "https://custom-stt.example/v1",
        "explicitly edited base URL must survive re-auth"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn android_unconfirmed_marker_survives_same_process_reopen_without_lock_leak() {
    crate::platform::block_on(async {
        let dir = std::env::temp_dir().join(codenomad_client::http::client_id().unwrap());
        let store_dir = dir.join("state");

        // When no Android app-data directory is available, marker persistence must fail closed.
        crate::platform::storage::reset_android_unconfirmed_dir_for_test(None);
        let gen0 = crate::platform::storage::begin_android_startup_check();
        assert!(
            crate::platform::storage::persist_unconfirmed_preference_writes(gen0)
                .await
                .is_err(),
            "marker persistence must fail closed when app data directory is unavailable"
        );

        // Configure the Android marker directory independently of `Store` (`state.lock`).
        crate::platform::storage::reset_android_unconfirmed_dir_for_test(Some(dir.clone()));
        let gen1 = crate::platform::storage::begin_android_startup_check();
        assert!(!crate::platform::storage::peek_unconfirmed_preference_writes_async(gen1).await);
        crate::platform::storage::persist_unconfirmed_preference_writes(gen1)
            .await
            .unwrap();

        // Opening and closing `Store` in the same process never collides with the marker.
        let store = crate::platform::storage::Store::open(store_dir.clone())
            .await
            .unwrap();
        drop(store);
        let reopened = crate::platform::storage::Store::open(store_dir.clone())
            .await
            .unwrap();
        drop(reopened);

        // Simulate same-process Activity recreation WITHOUT resetting process-global marker state:
        // Activity 2 gets a new startup generation, a stale clear cannot delete the flag, a delayed
        // worker from Activity 1 (`gen1`) is rejected before writing/dispatching, and even if
        // Activity 2 persists a new write before startup peeks, startup peek still detects the
        // leftover flag and preserves it until explicitly acknowledged by Activity 2.
        let gen2 = crate::platform::storage::begin_android_startup_check();
        assert!(
            crate::platform::storage::persist_unconfirmed_preference_writes(gen1)
                .await
                .is_err(),
            "delayed worker admitted by an earlier Activity generation must fail closed after Activity recreation"
        );
        crate::platform::storage::clear_unconfirmed_preference_writes();
        crate::platform::sleep(std::time::Duration::from_millis(20)).await;
        let flag_path = dir.join("preferences-unconfirmed.flag");
        assert!(
            flag_path.exists(),
            "stale clear must not erase the leftover marker before the new Activity peeks"
        );
        crate::platform::storage::persist_unconfirmed_preference_writes(gen2)
            .await
            .unwrap();
        assert!(
            crate::platform::storage::peek_unconfirmed_preference_writes_async(gen2).await,
            "same-process Activity recreation must detect the leftover crash flag even without resetting globals"
        );
        // Clearing BEFORE acknowledging the startup warning (or acknowledging with a stale
        // generation) must leave the flag on disk so pre-connection kills never lose the warning.
        crate::platform::storage::acknowledge_startup_unconfirmed_warning(gen1);
        crate::platform::sleep(std::time::Duration::from_millis(20)).await;
        crate::platform::storage::clear_unconfirmed_preference_writes();
        crate::platform::sleep(std::time::Duration::from_millis(40)).await;
        assert!(
            flag_path.exists(),
            "unacknowledged startup warning must keep the flag on disk"
        );

        // Once the warning is delivered and acknowledged for the current generation, clear removes
        // the flag cleanly.
        crate::platform::storage::acknowledge_startup_unconfirmed_warning(gen2);
        crate::platform::sleep(std::time::Duration::from_millis(20)).await;
        crate::platform::storage::clear_unconfirmed_preference_writes();
        let mut cleared = false;
        for _ in 0..40 {
            if !flag_path.exists() {
                cleared = true;
                break;
            }
            crate::platform::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(
            cleared,
            "clear must remove the flag once acknowledged and resolved"
        );
        crate::platform::storage::reset_android_unconfirmed_dir_for_test(None);
        let _ = std::fs::remove_dir_all(dir);
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn home_server_recovery_dismissal_reopens_from_settings_without_touching_saved_server() {
    use std::io::{Read, Write};

    let spawn_meta = |server_id: &'static str| {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(2) {
                let Ok(mut stream) = stream else {
                    break;
                };
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let body = format!(
                    r#"{{"serverId":"{server_id}","apiContract":1,"serverVersion":"1.2.0-dev","capabilities":["sidecars"],"localRequest":true}}"#
                );
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        format!("http://{addr}/")
    };
    let home_url = spawn_meta("srv-home-a");
    let saved_url = spawn_meta("srv-saved-b");
    let home_backend = crate::backend::Backend::unauthenticated(&home_url).unwrap();
    let saved_backend = crate::backend::Backend::unauthenticated(&saved_url).unwrap();
    crate::platform::block_on(async {
        home_backend.attest_server().await.unwrap();
        saved_backend.attest_server().await.unwrap();
    });

    let mut rt = inline_runtime((412.0, 915.0));
    rt.state.screen = crate::Screen::Launcher(Box::new(crate::launcher::Launcher::fixture()));
    let (_stream_tx, stream_rx) = codenomad_client::bounded(1);
    rt.update(|s, _| {
        let launcher = s.screen.launcher_mut().unwrap();
        launcher.connection = Some(home_backend.clone());
        launcher.server_id = Some("srv-home-a".into());
        let profile = codenomad_client::settings::servers::RemoteServerProfile {
            id: "saved-b".into(),
            name: "Saved B".into(),
            base_url: saved_url.clone(),
            skip_tls_verify: false,
            tls_pin: None,
            ssh: None,
            extra: Default::default(),
        };
        crate::launcher::saved_server::activate(
            launcher,
            Some(crate::launcher::saved_server::Selection::fixture_connected(
                profile,
                saved_backend.clone(),
                "srv-saved-b".into(),
            )),
        );
        // Simulate an active conversation stream on saved server B.
        s.incoming = Some(stream_rx);
        s.conversation_client_id = Some(saved_backend.client_id.clone());
        s.settings
            .shared
            .borrow_mut()
            .bind(Some(home_backend.clone()));
    });

    // Saved server B's conversation stream must NOT suppress home server A's Settings observer.
    assert!(
        !crate::workspace::has_conversation_stream_for(&rt.state, &home_backend),
        "conversation on saved server B must not match home server A"
    );
    assert!(
        crate::workspace::has_conversation_stream_for(&rt.state, &saved_backend),
        "conversation on saved server B must match saved server B"
    );

    // Home server A expires while browsing saved server B: must NOT ambush saved server B
    // and must NOT renew the input scope (which would dismiss active dialogs/pickers on B).
    let scope_before_expiry = rt.state.input_scope.clone();
    rt.update(|s, tx| {
        s.settings.shared.borrow_mut().require_authentication();
        crate::chat::authentication::expired_home_server(s, home_backend.clone());
        crate::settings::poll(s, tx);
    });
    rt.frame(0.02);
    assert!(
        rt.state.current_scope(&scope_before_expiry),
        "background home expiry must not renew input_scope and interrupt saved server B"
    );
    assert!(
        rt.find("direct-recovery-dialog").is_none(),
        "background home expiry must not ambush a user working on saved server B"
    );

    // Opening Settings exposes the home sign-in banner with the home server origin.
    rt.update(|s, tx| {
        open(s);
        crate::settings::poll(s, tx);
    });
    rt.frame(0.04);
    assert!(
        rt.find("settings-reopen-home-auth").is_some(),
        "Settings must expose an explicit action to open home sign-in"
    );
    assert!(
        rt.find("settings-reopen-home-origin").is_some(),
        "Settings home sign-in banner must identify the home server origin"
    );

    // Clicking the reopen button opens home recovery dialog with the target origin visible,
    // without renewing input_scope (so saved-server pickers/dialogs stay intact).
    let scope_before_reopen = rt.state.input_scope.clone();
    click_key(&mut rt, "settings-reopen-home-auth");
    rt.update(|s, tx| {
        crate::settings::poll(s, tx);
        s.direct_authentication.password = rune::TextEdit::new("typed-secret");
    });
    rt.frame(0.06);
    assert!(
        rt.state.current_scope(&scope_before_reopen),
        "opening home recovery must not renew input_scope and dismiss saved-server UI"
    );
    assert!(
        rt.find("direct-recovery-dialog").is_some(),
        "clicking settings-reopen-home-auth must open home recovery dialog above Settings"
    );
    assert!(
        rt.find("direct-recovery-target").is_some(),
        "home recovery dialog must clearly identify the home server origin"
    );

    // Pressing Escape / Android Back dismisses home recovery and clears credential fields.
    press_escape(&mut rt);
    rt.update(|s, tx| {
        crate::settings::poll(s, tx);
    });
    rt.frame(0.08);
    assert!(rt.find("direct-recovery-dialog").is_none());
    assert!(
        rt.state.direct_authentication.password.text.is_empty(),
        "Back/Escape dismissal must clear credential fields"
    );

    // Reopen again and verify Cancel also clears credentials while keeping saved server B active.
    click_key(&mut rt, "settings-reopen-home-auth");
    rt.update(|s, tx| {
        crate::settings::poll(s, tx);
        s.direct_authentication.password = rune::TextEdit::new("second-secret");
    });
    rt.frame(0.10);
    assert!(rt.find("direct-recovery-dialog").is_some());
    click_key(&mut rt, "direct-recovery-cancel");
    rt.update(|s, tx| {
        crate::settings::poll(s, tx);
    });
    rt.frame(0.12);
    assert!(rt.find("direct-recovery-dialog").is_none());
    assert!(
        rt.state.direct_authentication.password.text.is_empty(),
        "Cancel must clear credential fields"
    );
    assert!(
        rt.state
            .screen
            .launcher()
            .and_then(|l| l.saved_server.as_ref())
            .is_some(),
        "Cancel must keep saved server B active"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn config_files_discard_preserves_unconfirmed_write_and_triggers_save_warning() {
    let mut rt = inline_runtime((412.0, 915.0));
    rt.update(|s, _| {
        open(s);
        let mut prefs = s.settings.shared.borrow_mut();
        prefs.fixture();
        drop(prefs);
        s.settings.web.section = Section::ConfigFiles;
        s.settings.web.config_files.seed_dirty_unconfirmed_for_test(
            "opencode-json",
            "{\"a\":1}",
            "{\"a\":2}",
        );
    });
    rt.frame(0.02);

    // Closing Settings while the config draft is dirty opens the discard confirmation first.
    press_escape(&mut rt);
    assert!(
        rt.state.settings.web.confirm_config_close,
        "dirty Config Files draft must prompt to confirm discard"
    );
    assert!(rt.state.settings.web.shown());

    // Accepting discard drops only the dirty draft; the unconfirmed write must remain armed and
    // immediately surface the save warning instead of silently closing Settings.
    click_key(&mut rt, "file-decision-confirm");
    rt.frame(0.04);
    assert!(!rt.state.settings.web.confirm_config_close);
    assert!(
        rt.state.settings.web.config_files.has_unconfirmed_write(),
        "discarding the draft must not clear an unconfirmed Config Files write"
    );
    assert!(
        rt.state.settings.web.save_warning,
        "close flow must show save_warning when an unconfirmed Config Files write remains"
    );
    assert!(rt.state.settings.web.shown());

    // Acknowledging save_warning clears the unconfirmed flag and closes Settings.
    press_escape(&mut rt);
    assert!(!rt.state.settings.web.save_warning);
    assert!(!rt.state.settings.web.config_files.has_unconfirmed_write());
    assert!(!rt.state.settings.web.shown());
}
