use super::super::{
    responsive::{PaletteSection, SECTION_PICKER_TRIGGER_KEY, Section},
    web::{finish_server_open, open, open_section, pairing_required},
    window::can_open_palette_section,
};
use super::{click_key, inline_runtime, press_escape};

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
    rt.update(|s, _| open_section(s, Section::Notifications));
    rt.frame(0.02);
    assert!(rt.state.settings.web.shown());
    assert_eq!(rt.state.settings.web.section, Section::Notifications);
    assert!(rt.find("notifications").is_some());

    rt.update(|s, _| open_section(s, Section::Providers));
    rt.frame(0.02);
    assert_eq!(rt.state.settings.web.section, Section::Providers);
    assert!(rt.find("providers").is_some());

    rt.update(|s, _| open_section(s, Section::SideCars));
    rt.frame(0.02);
    assert_eq!(rt.state.settings.web.section, Section::SideCars);
    assert!(rt.find("sidecars").is_some());

    rt.update(|s, _| open_section(s, Section::Info));
    rt.frame(0.02);
    assert_eq!(rt.state.settings.web.section, Section::Info);
    assert!(rt.find("info").is_some());

    rt.update(|s, _| open_section(s, Section::Remote));
    rt.frame(0.02);
    assert!(rt.state.settings.web.shown());
    #[cfg(not(target_arch = "wasm32"))]
    assert_eq!(rt.state.settings.web.section, Section::Remote);
    #[cfg(target_arch = "wasm32")]
    assert_eq!(rt.state.settings.web.section, Section::General);

    rt.update(|s, _| open_section(s, Section::OpenCode));
    rt.frame(0.02);
    assert!(rt.state.settings.web.shown());
    assert_eq!(rt.state.settings.web.section, Section::OpenCode);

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
    rt.update(|s, _| open_section(s, Section::Info));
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
fn inline_panel_touch_controls_and_poll_lifecycle_work_without_separate_window() {
    let mut rt = inline_runtime((411.0, 890.0));
    rt.set_touch_controls(true);
    rt.update(|s, _| open_section(s, Section::Info));
    rt.frame(1.0);
    rt.frame(2.0);
    rt.frame(3.0);

    assert!(!pairing_required(&rt.state));
    let tree = rt.accessibility_json();
    assert!(crate::test_ui::find_node(&tree, "settings-compact-bar").is_some());
    let close_btn = crate::test_ui::find_node(&tree, "settings-close")
        .expect("settings-close button in compact bar");
    assert_eq!(close_btn["role"], "button");
    assert!(!close_btn["states"].to_string().contains("disabled"));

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

    // Activating the touch compact bar closes the inline panel.
    rt.click("settings-close");
    assert!(!rt.state.settings.web.shown());
    assert!(rt.find("embedded-preferences").is_none());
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

#[test]
fn inline_panel_palette_sections_open_directly_and_preserve_dirty_guards() {
    let mut rt = inline_runtime((411.0, 890.0));
    for section in PaletteSection::ALL {
        if matches!(section.section(), Section::Servers | Section::ConfigFiles) {
            assert!(
                !can_open_palette_section(&rt.state, section),
                "{section:?} must be denied without an attested matching host"
            );
            continue;
        }
        assert!(
            can_open_palette_section(&rt.state, section),
            "{section:?} should be openable on inline Settings"
        );
        rt.update(|s, _| open_section(s, section.section()));
        rt.frame(0.02);
        assert!(rt.state.settings.web.shown());
        assert_eq!(rt.state.settings.web.section, section.section());
        assert!(rt.find(section.section().pane_key()).is_some());
    }

    // Dirty palette draft still guards direct section opening.
    rt.update(|s, _| open_section(s, Section::General));
    rt.frame(0.02);
    click_key(&mut rt, "palette-new");
    assert!(rt.state.settings.web.general.dirty());
    rt.update(|s, _| open_section(s, Section::Advanced));
    rt.frame(0.02);
    assert_eq!(rt.state.settings.web.section, Section::General);
    assert_eq!(
        rt.state.settings.web.pending_section,
        Some(Section::Advanced)
    );
    assert!(rt.state.settings.web.general.dirty());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn inline_panel_stats_revalidates_against_active_project_backend() {
    use crate::files::test_http::Http;

    let stats = PaletteSection::from_nav_key(Section::Stats.nav_key()).unwrap();
    let http_with_stats = Http::attested("with-stats", &["service-usage"]);
    let http_no_stats = Http::attested("no-stats", &[]);

    let mut rt = inline_runtime((411.0, 890.0));
    rt.state
        .settings
        .shared
        .borrow_mut()
        .bind(Some(http_with_stats.backend.clone()));
    rt.state.settings.shared.borrow_mut().fixture();
    rt.state.settings.shared.borrow_mut().fixture_locale("en");

    // Capture a project with service-usage first so provider_target is populated.
    let mut launcher = crate::launcher::Launcher::fixture();
    launcher.connection = Some(http_with_stats.backend.clone());
    launcher.project = Some(crate::catalog::Project {
        id: "proj-stats".into(),
        path: "/tmp/stats".into(),
        temporary: false,
    });
    rt.state.screen = crate::screen::Screen::Launcher(Box::new(launcher));
    assert!(can_open_palette_section(&rt.state, stats));
    rt.update(|s, _| open_section(s, Section::Stats));
    rt.frame(0.02);
    assert_eq!(rt.state.settings.web.section, Section::Stats);

    // Switch active project to a backend without service-usage while stale provider_target remains.
    if let Some(launcher) = rt.state.screen.launcher_mut() {
        launcher.connection = Some(http_no_stats.backend.clone());
    }
    rt.state.settings.web.shown = false;
    rt.state.settings.web.section = Section::General;
    assert!(!can_open_palette_section(&rt.state, stats));
    rt.update(|s, _| open_section(s, Section::Stats));
    rt.frame(0.02);
    assert_eq!(
        rt.state.settings.web.section,
        Section::General,
        "Stats open must revalidate against the active project backend instead of stale provider_target"
    );

    // Switching back to the service-usage backend makes Stats openable again immediately.
    if let Some(launcher) = rt.state.screen.launcher_mut() {
        launcher.connection = Some(http_with_stats.backend.clone());
    }
    rt.state.settings.web.shown = false;
    assert!(can_open_palette_section(&rt.state, stats));
    rt.update(|s, _| open_section(s, Section::Stats));
    rt.frame(0.02);
    assert_eq!(rt.state.settings.web.section, Section::Stats);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn inline_panel_defers_host_sections_and_invalidates_on_pairing_epoch_failure_and_guards() {
    use crate::{
        files::test_http::{Http, wait},
        launcher::VersionMeta,
        platform,
    };

    let servers = PaletteSection::from_nav_key(Section::Servers.nav_key()).unwrap();
    let config = PaletteSection::from_nav_key(Section::ConfigFiles.nav_key()).unwrap();

    let setup_inline = |backend: crate::backend::Backend| {
        let mut rt = inline_runtime((411.0, 890.0));
        let (out, ready) = codenomad_client::bounded(8);
        rt.state.wake = std::sync::Arc::new(move || {
            let _ = out.try_send(());
        });
        rt.state
            .settings
            .shared
            .borrow_mut()
            .bind(Some(backend.clone()));
        rt.state.settings.shared.borrow_mut().fixture();
        rt.state.settings.shared.borrow_mut().fixture_locale("en");
        let mut launcher = crate::launcher::Launcher::fixture();
        launcher.connection = Some(backend);
        launcher.server_id = Some("srv-inline".into());
        launcher.version_meta = Some(VersionMeta::fixture_local_servers());
        rt.state.screen = crate::screen::Screen::Launcher(Box::new(launcher));
        (rt, ready)
    };

    let settle_inline_meta = |rt: &mut rune::Runtime<crate::State>,
                              http: &Http,
                              ready: &codenomad_client::Receiver<()>,
                              status: u16,
                              body: serde_json::Value| {
        while ready.try_recv().is_ok() {}
        rt.update(|s, _| {
            let mut prefs = s.settings.shared.borrow_mut();
            let _ = s.settings.web.poll(&mut prefs, &s.wake, true);
        });
        platform::block_on(async {
            let req = http.accept().await;
            assert!(
                req.header.starts_with("GET /api/meta "),
                "expected /api/meta probe first, got: {}",
                req.header
            );
            req.reply(status, body).await;
            while rt.state.settings.web.deferred_open.is_some() {
                wait(ready.recv()).await.unwrap();
                rt.update(|s, _| {
                    let mut prefs = s.settings.shared.borrow_mut();
                    let _ = s.settings.web.poll(&mut prefs, &s.wake, true);
                });
            }
        });
    };

    // 1. Cold inline open for Servers defers until HostSupport resolves /api/meta, without
    // eagerly turning on General's Memory reads, then enters Servers.
    let http_servers = Http::attested("srv-inline", &["config-files"]);
    let (mut rt, ready) = setup_inline(http_servers.backend.clone());
    assert!(can_open_palette_section(&rt.state, servers));
    assert!(can_open_palette_section(&rt.state, config));
    rt.update(|s, _| open_section(s, Section::Servers));
    assert!(rt.state.settings.web.shown());
    assert_eq!(rt.state.settings.web.section, Section::General);
    assert!(rt.state.settings.web.deferred_open.is_some());
    assert!(!rt.state.settings.shared.borrow().memory.visible);
    settle_inline_meta(
        &mut rt,
        &http_servers,
        &ready,
        200,
        serde_json::json!({
            "serverId": "srv-inline",
            "localRequest": true,
            "serversUsable": true,
            "capabilities": ["config-files"]
        }),
    );
    assert_eq!(rt.state.settings.web.section, Section::Servers);
    assert!(rt.state.settings.web.deferred_open.is_none());

    // 2. Warm panel on Shortcuts requesting deferred ConfigFiles stays on Shortcuts while probing
    // and stays there (no silent jump to General) if HostSupport reports support absent. Shortcuts
    // asks the server nothing, so the only /api/meta to answer is HostSupport's.
    let http_unsup = Http::attested("srv-inline", &["config-files"]);
    let (mut rt_unsup, ready_unsup) = setup_inline(http_unsup.backend.clone());
    rt_unsup.update(|s, _| open_section(s, Section::Shortcuts));
    assert_eq!(rt_unsup.state.settings.web.section, Section::Shortcuts);
    rt_unsup.update(|s, _| open_section(s, Section::ConfigFiles));
    assert_eq!(rt_unsup.state.settings.web.section, Section::Shortcuts);
    assert!(rt_unsup.state.settings.web.deferred_open.is_some());
    settle_inline_meta(
        &mut rt_unsup,
        &http_unsup,
        &ready_unsup,
        200,
        serde_json::json!({
            "serverId": "srv-inline",
            "localRequest": true,
            "serversUsable": false,
            "capabilities": []
        }),
    );
    assert_eq!(rt_unsup.state.settings.web.section, Section::Shortcuts);
    assert!(rt_unsup.state.settings.web.deferred_open.is_none());
    assert!(!can_open_palette_section(&rt_unsup.state, config));
    assert!(!can_open_palette_section(&rt_unsup.state, servers));

    // 3. HostSupport HTTP failure invalidates deferred_open without changing section.
    let http_fail = Http::attested("srv-inline", &["config-files"]);
    let (mut rt_fail, ready_fail) = setup_inline(http_fail.backend.clone());
    rt_fail.update(|s, _| open_section(s, Section::Shortcuts));
    rt_fail.update(|s, _| open_section(s, Section::ConfigFiles));
    assert!(rt_fail.state.settings.web.deferred_open.is_some());
    settle_inline_meta(
        &mut rt_fail,
        &http_fail,
        &ready_fail,
        500,
        serde_json::json!({"error": "down"}),
    );
    assert_eq!(rt_fail.state.settings.web.section, Section::Shortcuts);
    assert!(rt_fail.state.settings.web.deferred_open.is_none());
    assert!(!can_open_palette_section(&rt_fail.state, config));

    // 4. Pairing loss, binding_epoch change, manual reopen, and dirty palette confirmation guard
    // invalidate or protect deferred_open cleanly.
    let http_misc = Http::attested("srv-inline", &["config-files"]);
    let other = Http::attested("srv-inline-other", &["config-files"]);
    let (mut rt_pair, _) = setup_inline(http_misc.backend.clone());
    rt_pair.update(|s, _| open_section(s, Section::ConfigFiles));
    assert!(rt_pair.state.settings.web.deferred_open.is_some());
    rt_pair.update(|s, _| {
        let mut prefs = s.settings.shared.borrow_mut();
        let _ = s.settings.web.poll(&mut prefs, &s.wake, false);
    });
    assert!(rt_pair.state.settings.web.deferred_open.is_none());

    let (mut rt_epoch, _) = setup_inline(http_misc.backend.clone());
    rt_epoch.update(|s, _| open_section(s, Section::ConfigFiles));
    assert!(rt_epoch.state.settings.web.deferred_open.is_some());
    rt_epoch
        .state
        .settings
        .shared
        .borrow_mut()
        .bind(Some(other.backend));
    rt_epoch.update(|s, _| {
        let mut prefs = s.settings.shared.borrow_mut();
        let _ = s.settings.web.poll(&mut prefs, &s.wake, true);
    });
    assert!(rt_epoch.state.settings.web.deferred_open.is_none());
    assert!(rt_epoch.state.settings.shared.borrow().memory.visible);

    let (mut rt_reopen, _) = setup_inline(http_misc.backend.clone());
    rt_reopen.update(|s, _| open_section(s, Section::ConfigFiles));
    assert!(rt_reopen.state.settings.web.deferred_open.is_some());
    assert!(!rt_reopen.state.settings.shared.borrow().memory.visible);
    rt_reopen.update(|s, _| open(s));
    assert!(rt_reopen.state.settings.web.deferred_open.is_none());
    assert!(rt_reopen.state.settings.shared.borrow().memory.visible);
    // Open panel with an unacknowledged save warning preserves it across open/open_section calls.
    rt_reopen.state.settings.web.save_warning = true;
    rt_reopen.update(|s, _| open_section(s, Section::Info));
    assert!(rt_reopen.state.settings.web.save_warning);
    assert_eq!(rt_reopen.state.settings.web.section, Section::General);
    rt_reopen.update(|s, _| open(s));
    assert!(rt_reopen.state.settings.web.save_warning);

    // Cold deferred ConfigFiles cancelled via guarded close restores General Memory visibility.
    let (mut rt_close, _) = setup_inline(http_misc.backend.clone());
    rt_close.update(|s, _| open_section(s, Section::ConfigFiles));
    assert!(rt_close.state.settings.web.deferred_open.is_some());
    assert!(!rt_close.state.settings.shared.borrow().memory.visible);
    rt_close.frame(0.02);
    click_key(&mut rt_close, "palette-new");
    press_escape(&mut rt_close);
    assert!(rt_close.state.settings.web.deferred_open.is_none());
    assert!(rt_close.state.settings.web.confirm_palette_close);
    assert!(!rt_close.state.settings.shared.borrow().memory.visible);
    press_escape(&mut rt_close);
    assert!(!rt_close.state.settings.web.confirm_palette_close);
    assert_eq!(rt_close.state.settings.web.section, Section::General);
    assert!(rt_close.state.settings.shared.borrow().memory.visible);

    // Cold deferred ConfigFiles with dirty palette prompts discard without eager General Memory
    // reads, then restores Memory visibility when the user cancels.
    let http_dirty = Http::attested("srv-inline", &["config-files"]);
    let (mut rt_dirty, ready_dirty) = setup_inline(http_dirty.backend.clone());
    rt_dirty.update(|s, _| open_section(s, Section::ConfigFiles));
    assert!(rt_dirty.state.settings.web.deferred_open.is_some());
    assert!(!rt_dirty.state.settings.shared.borrow().memory.visible);
    rt_dirty.frame(0.02);
    click_key(&mut rt_dirty, "palette-new");
    assert!(rt_dirty.state.settings.web.general.dirty());
    assert!(rt_dirty.state.settings.web.pending_section.is_none());
    settle_inline_meta(
        &mut rt_dirty,
        &http_dirty,
        &ready_dirty,
        200,
        serde_json::json!({
            "serverId": "srv-inline",
            "localRequest": true,
            "serversUsable": true,
            "capabilities": ["config-files"]
        }),
    );
    assert!(rt_dirty.state.settings.web.deferred_open.is_none());
    assert_eq!(rt_dirty.state.settings.web.section, Section::General);
    assert_eq!(
        rt_dirty.state.settings.web.pending_section,
        Some(Section::ConfigFiles)
    );
    assert!(rt_dirty.state.settings.web.general.dirty());
    assert!(!rt_dirty.state.settings.shared.borrow().memory.visible);
    rt_dirty.frame(0.02);
    click_key(&mut rt_dirty, "file-decision-cancel");
    assert!(rt_dirty.state.settings.web.pending_section.is_none());
    assert_eq!(rt_dirty.state.settings.web.section, Section::General);
    assert!(rt_dirty.state.settings.web.general.dirty());
    assert!(rt_dirty.state.settings.shared.borrow().memory.visible);
}

#[test]
fn toast_close_button_is_clickable_above_inline_settings() {
    let mut rt = inline_runtime((900.0, 650.0));
    click_key(&mut rt, "open-preferences");
    assert!(rt.state.settings.web.shown());
    assert_eq!(rt.state.settings.web.section, Section::General);

    rt.update(|s, tx| {
        crate::shell::notifications::measure_notices(s, [0.0, 0.0, 900.0, 650.0], tx);
        crate::shell::notifications::local_error(s, "Update", "opencode 2.7.0");
    });
    rt.frame(0.02);
    rt.frame(0.02);
    assert!(rt.state.notifications.has_visible_bubbles());

    click_key(&mut rt, "notification-dismiss-0");
    assert!(!rt.state.notifications.has_visible_bubbles());
    assert!(rt.state.settings.web.shown());
    assert_eq!(rt.state.settings.web.section, Section::General);
}
