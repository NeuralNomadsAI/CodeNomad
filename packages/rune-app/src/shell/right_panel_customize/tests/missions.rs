use super::super::{
    SECTION_MCP, SECTION_TOKENS, current, poll, popover_view, reset,
    state::{dispatch_missions_activation, missions_save_error_message},
};
use crate::{State, backend::Backend, workspace::RightPanelTab};
use codenomad_client::plugins::MISSIONS_PLUGIN_ID;
use rune::Tx;
use rune_theme_codenomad::layout::Layout;

fn missions_popover_runtime(backend: Option<Backend>) -> rune::Runtime<State> {
    let mut state = crate::init();
    if let Some(backend) = backend {
        state.status_services.bind(&backend);
    }
    state.status_services.customize.popover_open = true;
    let mut rt = rune::Runtime::new(
        state,
        |s, _| {
            crate::strings::with_locale("en", || {
                rune::el().full_width().full_height().children(popover_view(
                    s,
                    360.0,
                    false,
                    false,
                    &[
                        RightPanelTab::Status,
                        RightPanelTab::Files,
                        RightPanelTab::Missions,
                    ],
                    &[SECTION_TOKENS, SECTION_MCP],
                ))
            })
        },
        (360.0, 560.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.02);
    rt
}

fn sample_missions_activation_reply(dir: &str, enabled: bool) -> serde_json::Value {
    serde_json::json!({
        "snapshot": {
            "location": { "directory": dir },
            "targets": [
                {
                    "scope": "global",
                    "path": "/home/u/.config/opencode/opencode.json",
                    "exists": true
                }
            ],
            "runtime": [],
            "configured": { "rules": [], "sources": [] },
            "controls": [
                {
                    "id": MISSIONS_PLUGIN_ID,
                    "builtin": false,
                    "orphan": false,
                    "managedBy": "codenomad",
                    "effective": if enabled { "enabled" } else { "disabled" },
                    "global": if enabled { "enabled" } else { "disabled" },
                    "project": "default"
                }
            ]
        },
        "reloadPending": false
    })
}

async fn wait_missions_activation_settled(state: &mut State) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while state
        .status_services
        .customize
        .missions_activation
        .is_some()
    {
        let _ = crate::strings::with_locale("en", || poll(state));
        if state
            .status_services
            .customize
            .missions_activation
            .is_none()
        {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for Missions plugin activation"
        );
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
}

#[test]
fn missions_disable_confirm_and_reenable_mutate_global_plugin_activation() {
    reset();
    crate::platform::block_on(async {
        let http = crate::files::test_http::Http::new().await;
        let mut backend = http.backend.clone();
        backend.session_directory = Some("/repo".into());
        let mut rt = missions_popover_runtime(Some(backend));

        // Click Missions -> opens confirmation dialog without sending any HTTP request yet.
        let (x, y) = rt.find("customize-tab-missions").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        assert!(
            rt.state
                .status_services
                .customize
                .missions_activation
                .is_none()
        );

        // Confirm disable -> dispatches PATCH /api/workspaces/owned/plugin-controls (enabled: false).
        let (ok_x, ok_y) = rt.find("customize-missions-disable-confirm").unwrap();
        rt.pointer_down(ok_x, ok_y);
        rt.pointer_up(ok_x, ok_y);
        rt.frame(0.02);
        assert!(current().is_tab_hidden("missions"));

        let disable_req = http.accept().await;
        assert!(
            disable_req
                .header
                .starts_with("PATCH /api/workspaces/owned/plugin-controls "),
            "{}",
            disable_req.header
        );
        assert_eq!(
            disable_req.body,
            serde_json::json!({
                "location": { "directory": "/repo" },
                "pluginId": MISSIONS_PLUGIN_ID,
                "scope": "global",
                "enabled": false,
                "managedBy": "codenomad",
            })
        );
        disable_req
            .reply(200, sample_missions_activation_reply("/repo", false))
            .await;
        wait_missions_activation_settled(&mut rt.state).await;
        assert!(rt.state.notifications.queued_messages().is_empty());

        // Direct re-enable -> dispatches PATCH /api/workspaces/owned/plugin-controls (enabled: true).
        let (x, y) = rt.find("customize-tab-missions").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        assert!(!current().is_tab_hidden("missions"));

        let enable_req = http.accept().await;
        assert!(
            enable_req
                .header
                .starts_with("PATCH /api/workspaces/owned/plugin-controls "),
            "{}",
            enable_req.header
        );
        assert_eq!(
            enable_req.body,
            serde_json::json!({
                "location": { "directory": "/repo" },
                "pluginId": MISSIONS_PLUGIN_ID,
                "scope": "global",
                "enabled": true,
                "managedBy": "codenomad",
            })
        );
        enable_req
            .reply(200, sample_missions_activation_reply("/repo", true))
            .await;
        wait_missions_activation_settled(&mut rt.state).await;
        assert!(rt.state.notifications.queued_messages().is_empty());
    });
    reset();
}

#[test]
fn missions_activation_failure_emits_opencode_error_notification_and_fences_scope_switch() {
    reset();
    crate::platform::block_on(async {
        let http = crate::files::test_http::Http::new().await;
        let mut backend = http.backend.clone();
        backend.session_directory = Some("/repo".into());
        let mut rt = missions_popover_runtime(Some(backend.clone()));

        // 1. Confirmed disable fails with HTTP 500 -> emits formatted save error toast.
        let (x, y) = rt.find("customize-tab-missions").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        let (ok_x, ok_y) = rt.find("customize-missions-disable-confirm").unwrap();
        rt.pointer_down(ok_x, ok_y);
        rt.pointer_up(ok_x, ok_y);
        rt.frame(0.02);

        let disable_req = http.accept().await;
        disable_req
            .reply(500, serde_json::json!({ "error": "boom" }))
            .await;
        wait_missions_activation_settled(&mut rt.state).await;

        let expected_msg = crate::strings::with_locale("en", missions_save_error_message);
        assert_eq!(expected_msg, "Could not save Missions in Global.");
        assert_eq!(
            rt.state.notifications.queued_messages(),
            vec![(
                crate::shell::notifications::Category::Opencode,
                expected_msg.clone()
            )]
        );

        // 2. Direct re-enable fails with HTTP 500 -> emits second save error toast.
        let (x, y) = rt.find("customize-tab-missions").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        let enable_req = http.accept().await;
        enable_req
            .reply(500, serde_json::json!({ "error": "boom" }))
            .await;
        wait_missions_activation_settled(&mut rt.state).await;
        assert_eq!(
            rt.state.notifications.queued_messages(),
            vec![
                (
                    crate::shell::notifications::Category::Opencode,
                    expected_msg.clone()
                ),
                (
                    crate::shell::notifications::Category::Opencode,
                    expected_msg
                ),
            ]
        );

        // 3. Switching workspace while a Missions mutation is in flight fences out late errors.
        let (x, y) = rt.find("customize-tab-missions").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        let (ok_x, ok_y) = rt.find("customize-missions-disable-confirm").unwrap();
        rt.pointer_down(ok_x, ok_y);
        rt.pointer_up(ok_x, ok_y);
        rt.frame(0.02);
        let stale_req = http.accept().await;
        let mut other_backend = backend;
        other_backend.workspace = "other".into();
        other_backend.session_directory = Some("/repo-other".into());
        rt.state.status_services.bind(&other_backend);
        stale_req
            .reply(500, serde_json::json!({ "error": "late" }))
            .await;
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        let _ = crate::strings::with_locale("en", || poll(&mut rt.state));
        assert_eq!(rt.state.notifications.queued_messages().len(), 2);
    });
    reset();
}

#[test]
fn missions_activation_fallback_dispatches_plugins_revalidation_in_same_poll_tick() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    reset();
    crate::platform::block_on(async {
        let http = crate::files::test_http::Http::new().await;
        let mut backend = http.backend.clone();
        backend.session.clear();
        backend.session_directory = Some("/repo".into());

        let mut s = crate::init();
        let mut launcher = crate::launcher::Launcher::fixture();
        launcher.project = Some(crate::catalog::Project {
            id: "owned".into(),
            path: "/repo".into(),
            temporary: false,
        });
        s.screen = crate::Screen::Chat {
            launcher: Some(Box::new(launcher)),
        };
        s.status_services.fold_mcp();
        s.status_services.background_shells.expanded = false;
        s.status_services.bind(&backend);
        s.status_services.online(true);
        let mut tx = Tx::default();
        let _ = s.shell.measure(1400.0, 880.0, false, false, &mut tx);
        assert!(
            crate::shell::right_panel_visible(&s),
            "right panel must be visible for status_services::poll"
        );

        let woken = Arc::new(AtomicBool::new(false));
        let wake_flag = woken.clone();
        s.wake = Arc::new(move || {
            wake_flag.store(true, Ordering::Release);
        });

        // 1. Complete the sole initial PluginsPanel GET so it is settled and idle.
        let _ = crate::strings::with_locale("en", || {
            crate::shell::status_services::poll(&mut s, 1.0, &mut tx)
        });
        let initial_get = http.accept().await;
        assert!(
            initial_get
                .header
                .starts_with("GET /api/workspaces/owned/plugin-controls?directory=%2Frepo "),
            "{}",
            initial_get.header
        );
        let snapshot = sample_missions_activation_reply("/repo", true)["snapshot"].clone();
        initial_get.reply(200, snapshot).await;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while !woken.load(Ordering::Acquire) {
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for initial plugin controls snapshot"
            );
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        let _ = crate::strings::with_locale("en", || {
            crate::shell::status_services::poll(&mut s, 1.1, &mut tx)
        });
        assert!(!s.status_services.plugins.reading());

        // 2. Dispatch Missions Global disable PATCH and return HTTP 500 (fallback Err(_) path).
        woken.store(false, Ordering::Release);
        dispatch_missions_activation(&mut s, false);
        let patch_req = http.accept().await;
        assert!(
            patch_req
                .header
                .starts_with("PATCH /api/workspaces/owned/plugin-controls "),
            "{}",
            patch_req.header
        );
        patch_req
            .reply(500, serde_json::json!({ "error": "boom" }))
            .await;

        // Wait for the background task's single wake().
        let wake_deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while !woken.load(Ordering::Acquire) {
            assert!(
                std::time::Instant::now() < wake_deadline,
                "timed out waiting for Missions activation wake"
            );
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }

        // 3. A SINGLE status_services::poll call must settle Missions AND immediately start
        //    the follow-up GET /api/workspaces/owned/plugin-controls in the same tick.
        let changed = crate::strings::with_locale("en", || {
            crate::shell::status_services::poll(&mut s, 2.0, &mut tx)
        });
        assert!(changed);
        assert!(s.status_services.customize.missions_activation.is_none());
        assert!(
            s.status_services.plugins.reading(),
            "PluginsPanel must start revalidation GET during the same status_services::poll tick"
        );

        let revalidation_get = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            http.accept(),
        )
        .await
        .expect("follow-up GET /api/workspaces/owned/plugin-controls was not dispatched on the same poll tick");
        assert!(
            revalidation_get
                .header
                .starts_with("GET /api/workspaces/owned/plugin-controls?directory=%2Frepo "),
            "{}",
            revalidation_get.header
        );
        let snapshot = sample_missions_activation_reply("/repo", true)["snapshot"].clone();
        revalidation_get.reply(200, snapshot).await;
    });
    reset();
}
