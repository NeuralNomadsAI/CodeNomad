use super::super::{
    responsive::{PaletteSection, SECTION_PICKER_TRIGGER_KEY, Section},
    web::{finish_server_open, open, open_section, pairing_required},
    window::can_open_palette_section,
};
use super::{click_key, inline_runtime, press_escape};

fn bounds_by_key(tree: &rune::rune_json::Value, key: &str) -> [f64; 4] {
    fn find<'a>(node: &'a rune::rune_json::Value, key: &str) -> Option<&'a rune::rune_json::Value> {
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
fn inline_panel_touch_targets_and_poll_lifecycle_work_without_separate_window() {
    let mut rt = inline_runtime((411.0, 890.0));
    rt.set_touch_controls(true);
    rt.update(|s, _| open_section(s, Section::Info));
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
    use crate::files::test_http::{Http, wait};
    use crate::platform;
    use serde_json::json;

    let stats = PaletteSection::from_nav_key(Section::Stats.nav_key()).unwrap();
    let (http_with_stats, http_no_stats) = platform::block_on(async {
        let with_stats = Http::new().await;
        let backend = with_stats.backend.clone();
        let attest = tokio::spawn(async move { backend.attest_server().await.unwrap() });
        with_stats
            .accept()
            .await
            .reply(
                200,
                json!({"apiContract": 1, "serverId": "with-stats", "capabilities": ["service-usage"]}),
            )
            .await;
        assert_eq!(wait(attest).await.unwrap(), "with-stats");

        let no_stats = Http::new().await;
        let backend = no_stats.backend.clone();
        let attest = tokio::spawn(async move { backend.attest_server().await.unwrap() });
        no_stats
            .accept()
            .await
            .reply(
                200,
                json!({"apiContract": 1, "serverId": "no-stats", "capabilities": []}),
            )
            .await;
        assert_eq!(wait(attest).await.unwrap(), "no-stats");
        (with_stats, no_stats)
    });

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
