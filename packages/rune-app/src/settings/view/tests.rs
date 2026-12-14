use super::*;
mod mobile_responsive;
mod palettes_startup;
mod real_bench_pr1_pr5;
mod shell;
use rune::{Env, Runtime};
use serde_json::Value;

#[test]
fn settings_window_stays_compact_for_windows_debug_stack() {
    let size = std::mem::size_of::<Window>();
    assert!(
        size <= 2 * 1024,
        "settings::view::Window grew to {size} bytes; keep section sub-states boxed to stay within Windows's debug stack"
    );
}

#[test]
fn long_reply_switch_is_enabled_with_keyboard_help() {
    fn find_switch(tree: &Value) -> Option<&Value> {
        if tree["role"] == "check-box" && tree["name"] == "Hold long assistant replies" {
            return Some(tree);
        }
        tree["children"].as_array()?.iter().find_map(find_switch)
    }

    let state = Window {
        section: Section::Advanced,
        ..Window::default()
    };
    let mut prefs = state.shared.borrow_mut();
    prefs.fixture();
    prefs.fixture_locale("en");
    prefs.backend = Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    drop(prefs);
    let mut rt = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(false, 1.0));
    rt.frame(0.0);
    let tree = rt.accessibility_json();
    let switch = find_switch(&tree).unwrap();
    let states = switch["states"].as_array().unwrap();
    assert!(!states.contains(&Value::from("disabled")));
    assert!(states.contains(&Value::from("checked")));
    rt.update(|_, tx| tx.focus("advanced-help-holdLongAssistantReplies", true));
    rt.frame(0.02);
    rt.key(rune::KeyEvent {
        key: rune::Key::Text(" ".into()),
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert!(rt.state.advanced_help == Some(crate::settings::advanced::Toggle::LongReplies));
}

#[test]
fn advanced_credit_balance_switch_updates_usage_before_the_save_receipt() {
    let state = Window {
        section: Section::Advanced,
        ..Window::default()
    };
    let mut root = crate::init();
    root.settings.shared = state.shared.clone();
    let mut prefs = state.shared.borrow_mut();
    prefs.fixture();
    prefs.fixture_locale("en");
    prefs.backend = Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    drop(prefs);
    let data = serde_json::from_value(serde_json::json!({
        "requestedProviderId": "fixture",
        "providerID": "fixture",
        "providerName": "Fixture",
        "supported": true,
        "configured": true,
        "ok": true,
        "windows": {
            "credits_balance:Team": { "usedPercent": null, "resetAt": null },
            "credits": { "usedPercent": 12.0, "resetAt": null }
        }
    }))
    .unwrap();
    let mut usage = Runtime::new(
        (root, data),
        |(s, data), cx| {
            rune_theme_codenomad::layout::render(cx, |_| {
                crate::shell::status_usage::fixture_view(data, s)
            })
        },
        (480.0, 360.0),
        Env::new(false, 1.0),
    );
    usage.frame(0.02);
    assert!(usage.find("credits_balance:Team").is_none());
    assert!(usage.find("credits").is_some());
    let mut rt = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(false, 1.0));
    rt.frame(0.0);
    rt.update(|_, tx| tx.focus("advanced-switch-showProviderUsageCreditBalance", true));
    rt.frame(0.02);
    rt.key(rune::Key::Enter.into());
    rt.frame(0.02);
    assert!(
        rt.state
            .shared
            .borrow()
            .advanced_pending(crate::settings::advanced::Toggle::ProviderBalance)
    );
    usage.update(|_, _| {});
    usage.frame(0.02);
    assert!(usage.find("credits_balance:Team").is_some());
    assert!(usage.find("credits").is_some());
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
#[test]
fn desktop_second_launch_advanced_switch_is_enabled_and_stages_change() {
    fn find_switch(tree: &Value) -> Option<&Value> {
        if tree["role"] == "check-box" && tree["name"] == "Focus existing window on second launch" {
            return Some(tree);
        }
        tree["children"].as_array()?.iter().find_map(find_switch)
    }

    let state = Window {
        section: Section::Advanced,
        ..Window::default()
    };
    let mut prefs = state.shared.borrow_mut();
    prefs.fixture();
    prefs.fixture_locale("en");
    prefs.backend = Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    drop(prefs);
    let mut rt = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(false, 1.0));
    rt.frame(0.0);
    let tree = rt.accessibility_json();
    let switch = find_switch(&tree).unwrap();
    let states = switch["states"].as_array().unwrap();
    assert!(!states.contains(&Value::from("disabled")));
    assert!(!states.contains(&Value::from("checked")));

    rt.state
        .shared
        .borrow_mut()
        .set_advanced_toggle(crate::settings::advanced::Toggle::SecondLaunch, true);
    assert!(
        rt.state
            .shared
            .borrow()
            .advanced_pending(crate::settings::advanced::Toggle::SecondLaunch)
    );
}

#[test]
fn advanced_session_toggles_are_enabled_with_their_help_descriptions() {
    fn find_switch<'a>(tree: &'a Value, name: &str) -> Option<&'a Value> {
        if tree["role"] == "check-box" && tree["name"] == name {
            return Some(tree);
        }
        tree["children"]
            .as_array()?
            .iter()
            .find_map(|child| find_switch(child, name))
    }

    let state = Window {
        section: Section::Advanced,
        ..Window::default()
    };
    let mut prefs = state.shared.borrow_mut();
    prefs.fixture();
    prefs.fixture_locale("en");
    prefs.backend = Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    drop(prefs);
    let mut rt = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(false, 1.0));
    rt.frame(0.0);
    let tree = rt.accessibility_json();
    crate::strings::with_locale("en", || {
        for (name, help_key) in [
            (
                "Auto-cleanup blank sessions",
                "settings.behavior.autoCleanup.subtitle",
            ),
            (
                "Keep subagent idle markers",
                "settings.behavior.keepUnseenSubagentIdle.subtitle",
            ),
        ] {
            let switch = find_switch(&tree, name).expect(name);
            let states = switch["states"].as_array().unwrap();
            assert!(
                !states.contains(&Value::from("disabled")),
                "{name} must be enabled"
            );
            assert!(
                states.contains(&Value::from("checked")),
                "{name} must default to checked"
            );
            assert_eq!(
                switch["description"].as_str(),
                Some(crate::strings::t(help_key)),
                "{name} description must use its real subtitle"
            );
        }
    });
}

#[test]
fn keyboard_shortcuts_records_the_focused_save_binding() {
    let mut state = Window {
        section: Section::Shortcuts,
        ..Window::default()
    };
    state.shortcut_filter.replace_text("Save file");
    state.shared.borrow_mut().fixture();
    state.shared.borrow_mut().fixture_locale("en");
    state.shared.borrow_mut().backend =
        Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    let mut rt = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(false, 1.0));
    rt.frame(0.02);
    let click_edit = |rt: &mut Runtime<Window>| {
        let (x, y) = rt.find("settings-file-save-edit").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        assert!(rt.state.recording_shortcut);
    };
    click_edit(&mut rt);
    rt.key(rune::KeyEvent {
        key: rune::Key::Escape,
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert!(!rt.state.recording_shortcut);
    assert!(!rt.state.shared.borrow().file_save_pending());
    click_edit(&mut rt);
    rt.window_focus(false);
    rt.frame(0.02);
    rt.window_focus(true);
    rt.frame(0.02);
    assert!(!rt.state.recording_shortcut);
    // Newly wired shell shortcuts have unique edit keys and can record bindings too.
    rt.update(|s, _| s.shortcut_filter.replace_text("Previous app tab"));
    rt.frame(0.02);
    let (x, y) = rt.find("settings-instance-prev-edit").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert!(rt.state.recording_shortcut);
    rt.key(rune::KeyEvent {
        key: rune::Key::Escape,
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert!(!rt.state.recording_shortcut);
    rt.update(|s, _| s.shortcut_filter.replace_text("Save file"));
    rt.frame(0.02);

    click_edit(&mut rt);
    rt.key(rune::KeyEvent {
        key: rune::Key::Function(8),
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert!(!rt.state.recording_shortcut);
    assert!(rt.state.shared.borrow().file_save_pending());
}

#[test]
fn stats_tab_mounts_without_opening_a_project() {
    let state = Window::default();
    state.shared.borrow_mut().fixture();
    let mut rt = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(false, 1.0));
    rt.frame(0.0);
    let (x, y) = rt.find("settings-stats").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert!(rt.state.section == Section::Stats);
    let tree = rt.accessibility_json().to_string();
    let expected = crate::strings::with_locale(
        rt.state
            .shared
            .borrow()
            .locale()
            .unwrap_or_else(crate::strings::locale),
        || t("settings.usage.noProject"),
    );
    assert!(tree.contains(expected), "{tree}");
    assert!(rt.find("stats-refresh").is_none());
    assert!(rt.find("stats-period").is_none());
}

#[test]
fn notifications_tab_mounts_the_routing_table_and_the_focused_switch() {
    let mut state = Window::default();
    state.notification_permission.value = notification_settings::Permission::Granted;
    {
        let mut prefs = state.shared.borrow_mut();
        prefs.fixture();
        prefs.backend =
            Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    }
    let mut rt = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(false, 1.0));
    rt.frame(0.0);
    assert!(node(&rt.accessibility_json(), "updates-system").is_none());
    let (x, y) = rt.find("settings-notifications").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    let tree = rt.accessibility_json();
    let system = node(&tree, "updates-system").unwrap();
    assert_eq!(system["role"], "check-box");
    assert!(system["states"].to_string().contains("\"checked\""));
    assert_eq!(
        node(&tree, "notifications-allow-focused").unwrap()["role"],
        "check-box"
    );
}

#[test]
fn contrast_control_changes_only_the_contrast_choice() {
    let state = Window::default();
    state.shared.borrow_mut().fixture();
    state.shared.borrow_mut().backend =
        Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    let mut rt = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(false, 1.0));
    rt.set_system_increased_contrast(true);
    rt.frame(0.02);
    let tree = rt.accessibility_json();
    let group = node(&tree, "contrast-mode").unwrap();
    let off = node(group, "contrast-mode-segment2").unwrap();
    let bounds = off["bounds"].as_array().unwrap();
    let center =
        |i: usize| (bounds[i].as_f64().unwrap() + bounds[i + 2].as_f64().unwrap() / 2.0) as f32;
    rt.pointer_down(center(0), center(1));
    rt.pointer_up(center(0), center(1));
    rt.frame(0.02);
    let prefs = rt.state.shared.borrow();
    assert_eq!(prefs.contrast(), "off");
    assert_eq!(prefs.mode_display(), "system");
    assert!(!super::super::effective_contrast(prefs.contrast(), true));
}

fn node<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
    if tree["key"] == key {
        return Some(tree);
    }
    tree["children"]
        .as_array()?
        .iter()
        .find_map(|child| node(child, key))
}

fn listbox(tree: &Value) -> Option<&Value> {
    if tree["role"] == "list-box" {
        return Some(tree);
    }
    tree["children"].as_array()?.iter().find_map(listbox)
}

#[test]
fn settings_opencode_focus_refreshes_without_forcing_a_registry_recheck() {
    crate::platform::block_on(async {
        use std::time::Duration;
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            time::timeout,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let backend = crate::backend::Backend::unauthenticated(&format!(
            "http://{}/",
            listener.local_addr().unwrap()
        ))
        .unwrap();
        let state = Window {
            section: Section::OpenCode,
            ..Window::default()
        };
        state.shared.borrow_mut().fixture();
        state.shared.borrow_mut().backend = Some(backend);
        state.shared.borrow_mut().window_wake = Some(std::sync::Arc::new(|| {}));
        let mut rt = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(false, 1.0));
        rt.frame(0.0);
        rt.window_focus(false);
        rt.window_focus(true);
        rt.frame(0.02);
        let accept = || async {
            let mut socket = timeout(Duration::from_secs(3), listener.accept())
                .await
                .unwrap()
                .unwrap()
                .0;
            let mut request = Vec::new();
            timeout(Duration::from_secs(3), async {
                while !request.ends_with(b"\r\n\r\n") {
                    request.push(socket.read_u8().await.unwrap());
                }
            })
            .await
            .unwrap();
            assert!(request.starts_with(b"GET /api/opencode/update HTTP/1.1\r\n"));
            socket
        };
        let mut first = accept().await;
        for _ in 0..2 {
            rt.window_focus(false);
            rt.window_focus(true);
            rt.frame(0.02);
        }
        assert!(
            timeout(Duration::from_millis(100), listener.accept())
                .await
                .is_err()
        );
        let body = r#"{"state":"ready","serviceState":"ready","currentVersion":"2.3.0"}"#;
        first
            .write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        timeout(Duration::from_secs(3), async {
            while !rt.state.opencode.poll() {
                crate::platform::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        rt.state.check_opencode(None);
        let _second = accept().await;
        assert!(
            timeout(Duration::from_millis(100), listener.accept())
                .await
                .is_err()
        );
    });
}

#[test]
fn settings_shutdown_failure_warning_requires_visible_acknowledgement() {
    let mut control = Runtime::new((), |_, _| rune::col(), (460.0, 150.0), Env::default());
    control.update(|_, tx| tx.close_window());
    let close = control.take_shell_request().expect("close request");

    for key in [
        rune::Key::Escape,
        rune::Key::Enter,
        rune::Key::Text(" ".into()),
    ] {
        let mut rt = Runtime::new("en", save_warning, (460.0, 150.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.frame(0.02);
        rt.frame(0.02);
        let tree = rt.accessibility_json().to_string();
        assert!(tree.contains("Could not save the preference."));
        assert!(tree.contains("\"role\":\"alert\""));
        assert!(tree.contains("\"name\":\"OK\""));
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("settings-save-warning-ok") && el.focused),
            "save_warning OK button must receive initial autofocus"
        );
        // A standalone Runtime leaves programmatic close requests for its host to consume.
        assert_eq!(rt.take_shell_request(), None);
        rt.key(rune::KeyEvent {
            key: key.clone(),
            mods: rune::Mods::default(),
        });
        rt.frame(0.02);
        assert_eq!(
            rt.take_shell_request(),
            Some(close),
            "save_warning must close on {key:?}"
        );
    }
}

#[test]
fn settings_opencode_versions_and_fold_use_the_runtime() {
    let mut state = Window::default();
    state.shared.borrow_mut().fixture();
    state.opencode.fixture();
    let mut rt = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(false, 1.0));
    rt.frame(0.0);
    let click = |rt: &mut Runtime<Window>, key| {
        let (x, y) = rt.find(key).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
    };
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("Installed version")
    );
    click(&mut rt, "settings-opencode");
    let before = rt.accessibility_json().to_string();
    assert!(before.contains("2.3.0") && before.contains("2.2.5"));
    assert!(!before.contains("Minimum version"));
    click(&mut rt, "trigger");
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Minimum version")
    );
    click(&mut rt, "settings-general");
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("Installed version")
    );
}

#[test]
fn settings_palette_selector_uses_active_appearance_and_returns_focus_on_escape() {
    for (dark, option, absent) in [(false, "Linen", "Basalt"), (true, "Basalt", "Linen")] {
        let state = Window::default();
        state.shared.borrow_mut().fixture();
        let mut runtime = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(dark, 1.0));
        runtime.frame(0.0);
        let tree = runtime.accessibility_json();
        assert_eq!(node(&tree, "locale-trigger").unwrap()["value"], "English");
        let (x, y) = runtime.find("palette-trigger").unwrap();
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(0.02);
        let tree = runtime.accessibility_json();
        let list = listbox(&tree).expect("open palette menu");
        assert!(list.to_string().contains(option));
        assert!(!list.to_string().contains(absent));
        runtime.key(rune::KeyEvent {
            key: rune::Key::Escape,
            mods: rune::Mods::default(),
        });
        runtime.frame(0.02);
        let tree = runtime.accessibility_json();
        assert!(listbox(&tree).is_none());
        let trigger = node(&tree, "palette-trigger").unwrap();
        assert!(trigger["states"].to_string().contains("collapsed"));
        assert!(trigger["states"].to_string().contains("focused"));
    }
}

#[test]
fn settings_palette_menu_tracks_effective_appearance_and_returns_keyboard_focus() {
    let state = Window::default();
    state.shared.borrow_mut().fixture();
    let mut runtime = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(false, 1.0));
    let press = |rt: &mut Runtime<Window>, key| {
        let event = rune::KeyEvent {
            key,
            mods: rune::Mods::default(),
        };
        rt.key(event.clone());
        rt.key_up(event);
        rt.frame(0.02);
    };
    runtime.frame(0.0);
    runtime.update(|_, tx| tx.focus("palette-trigger", true));
    runtime.frame(0.02);
    press(&mut runtime, rune::Key::Enter);
    press(&mut runtime, rune::Key::Down);
    let tree = runtime.accessibility_json();
    let menu = listbox(&tree).unwrap();
    assert!(menu.to_string().contains("Linen"));
    assert!(menu.to_string().contains("focused"));

    runtime.update(|s, _| s.shared.borrow_mut().fixture_mode("light"));
    runtime.frame(0.02);
    let tree_after_same_slot = runtime.accessibility_json();
    assert_eq!(listbox(&tree_after_same_slot).unwrap(), menu);
    runtime.update(|s, _| s.shared.borrow_mut().fixture_mode("system"));
    runtime.set_system_dark(true);
    runtime.frame(0.02);
    let tree = runtime.accessibility_json();
    assert!(listbox(&tree).is_none());
    assert!(
        node(&tree, "palette-trigger").unwrap()["states"]
            .to_string()
            .contains("focused")
    );
    press(&mut runtime, rune::Key::Enter);
    let tree = runtime.accessibility_json();
    assert!(listbox(&tree).unwrap().to_string().contains("Basalt"));
    runtime.update(|s, _| s.shared.borrow_mut().fixture_mode("light"));
    runtime.frame(0.02);
    assert!(listbox(&runtime.accessibility_json()).is_none());
}

#[test]
fn settings_palette_pointer_release_cannot_commit_a_stale_system_slot() {
    for change_theme in [false, true] {
        let state = Window::default();
        let mut prefs = state.shared.borrow_mut();
        prefs.fixture();
        prefs.backend = Some(
            crate::platform::block_on(crate::backend::Backend::connect("http://127.0.0.1:9/", ""))
                .unwrap(),
        );
        drop(prefs);
        let mut runtime = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(false, 1.0));
        runtime.frame(0.0);
        let (x, y) = runtime.find("palette-trigger").unwrap();
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(0.02);
        let (x, y) = runtime.find("option1").unwrap();
        runtime.pointer_down(x, y);
        runtime.frame(0.02);
        runtime.pointer_up(x, y);
        runtime.set_system_dark(change_theme);
        runtime.frame(0.02);
        let prefs = runtime.state.shared.borrow();
        assert_eq!(
            prefs.palette_display(false).unwrap().id == "light",
            change_theme
        );
        assert!(listbox(&runtime.accessibility_json()).is_none());
    }
}

#[test]
fn settings_closed_palette_arrow_keeps_focus_and_advances_the_display() {
    let state = Window::default();
    let mut prefs = state.shared.borrow_mut();
    prefs.fixture();
    prefs.backend = Some(
        crate::platform::block_on(crate::backend::Backend::connect("http://127.0.0.1:9/", ""))
            .unwrap(),
    );
    drop(prefs);
    let mut runtime = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime.update(|_, tx| tx.focus("palette-trigger", true));
    runtime.frame(0.02);
    for name in ["Mist", "Slate", "Clay"] {
        let event = rune::KeyEvent {
            key: rune::Key::Down,
            mods: rune::Mods::default(),
        };
        runtime.key(event.clone());
        runtime.key_up(event);
        runtime.frame(0.02);
        let tree = runtime.accessibility_json();
        let trigger = node(&tree, "palette-trigger").unwrap();
        assert_eq!(trigger["value"], name);
        assert!(trigger["states"].to_string().contains("focused"));
        assert!(listbox(&tree).is_none());
    }
}

#[test]
fn settings_mode_keeps_keyboard_focus_while_the_choice_is_unconfirmed() {
    let state = Window::default();
    let mut prefs = state.shared.borrow_mut();
    prefs.fixture();
    prefs.backend = Some(
        crate::platform::block_on(crate::backend::Backend::connect("http://127.0.0.1:9/", ""))
            .unwrap(),
    );
    drop(prefs);
    let mut runtime = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(false, 1.0));
    runtime.frame(0.0);
    runtime.update(|_, tx| tx.focus("theme-mode-segment0", true));
    runtime.frame(0.02);
    for key in ["theme-mode-segment1", "theme-mode-segment2"] {
        let event = rune::KeyEvent {
            key: rune::Key::Right,
            mods: rune::Mods::default(),
        };
        runtime.key(event.clone());
        runtime.key_up(event);
        runtime.frame(0.02);
        let tree = runtime.accessibility_json();
        assert!(
            node(&tree, key).unwrap()["states"]
                .to_string()
                .contains("focused")
        );
    }
    let prefs = runtime.state.shared.borrow();
    assert_eq!(prefs.mode(), "system");
    assert_eq!(prefs.mode_display(), "light");
    assert!(!prefs.palette_ready());
}

#[test]
fn settings_language_picker_opens_with_enter() {
    let state = Window::default();
    state.shared.borrow_mut().fixture();
    let mut runtime = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(false, 1.0));
    runtime.frame(0.0);
    runtime.update(|_, tx| tx.focus("locale-trigger", true));
    runtime.frame(0.02);
    runtime.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods::default(),
    });
    runtime.frame(0.02);
    let tree = runtime.accessibility_json();
    assert!(listbox(&tree).unwrap().to_string().contains("Français"));
}

#[test]
fn conversation_preferences_show_the_tokens_choice_on_a_new_profile() {
    let state = Window::default();
    state.shared.borrow_mut().fixture();
    let mut runtime = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(false, 1.0));
    runtime.frame(0.0);
    let (x, y) = runtime.find("settings-conversation").unwrap();
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    for _ in 0..8 {
        runtime.frame(0.02);
    }
    let tree = runtime.accessibility_json();
    let row = node(&tree, "usage-visibility-trigger").unwrap().to_string();
    assert!(row.contains("Tokens") && row.contains("Hidden"), "{row}");
}

#[test]
fn pending_permissions_keep_tab_focus_and_refuse_new_toggles() {
    const KEY: &str = "behavior-newConversationPermissions";
    let state = Window::default();
    let mut prefs = state.shared.borrow_mut();
    prefs.fixture_locale("en");
    prefs.backend = Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    drop(prefs);
    let mut rt = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(false, 1.0));
    rt.frame(0.0);
    rt.update(|_, tx| tx.focus(KEY, true));
    rt.frame(0.02);
    let focused = |rt: &Runtime<Window>| {
        let a11y = rt.accessibility_json();
        node(&a11y, KEY).unwrap()["states"]
            .to_string()
            .contains("focused")
    };
    assert!(focused(&rt));
    rt.update(|s, _| {
        s.shared
            .borrow_mut()
            .set_new_conversation_permissions("supervised")
    });
    rt.frame(0.02);
    assert!(focused(&rt));
    let checkbox = rt
        .elements()
        .into_iter()
        .find(|entry| entry.key.as_deref() == Some(KEY))
        .unwrap();
    assert!(checkbox.focusable);

    let press = |rt: &mut Runtime<Window>, key| {
        rt.key(rune::KeyEvent {
            key,
            mods: Default::default(),
        });
        rt.frame(0.02);
    };
    press(&mut rt, rune::Key::Tab);
    assert!(!focused(&rt));
    rt.key(rune::KeyEvent {
        key: rune::Key::Tab,
        mods: rune::Mods {
            shift: true,
            ..Default::default()
        },
    });
    rt.frame(0.02);
    assert!(
        focused(&rt),
        "Tab navigation still includes the pending control"
    );
    let revision_before = rt.state.shared.borrow().revision;
    press(&mut rt, rune::Key::Enter);
    press(&mut rt, rune::Key::Text(" ".into()));
    let (x, y) = rt.find(KEY).unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert_eq!(rt.state.shared.borrow().revision, revision_before);
    assert_eq!(
        rt.state.shared.borrow().new_conversation_permissions(),
        "autonomous"
    );
}

#[test]
fn behavior_permissions_checkbox_toggles_with_keyboard_and_stays_checked_until_confirmed() {
    const KEY: &str = "behavior-newConversationPermissions";
    let state = Window::default();
    {
        let mut prefs = state.shared.borrow_mut();
        prefs.fixture_locale("en");
        prefs.backend =
            Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    }
    let mut rt = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(false, 1.0));
    rt.frame(0.0);
    let initial = rt.accessibility_json();
    let initial_box = node(&initial, KEY).unwrap();
    assert_eq!(initial_box["role"], "check-box");
    assert_eq!(
        initial_box["name"],
        "Autonomous permissions for new conversations"
    );
    assert!(
        initial_box["states"]
            .as_array()
            .unwrap()
            .contains(&Value::from("checked"))
    );
    rt.update(|_, tx| tx.focus(KEY, true));
    rt.frame(0.02);
    assert!(
        !rt.state
            .shared
            .borrow()
            .new_conversation_permissions_pending()
    );
    rt.key(rune::KeyEvent {
        key: rune::Key::Text(" ".into()),
        mods: Default::default(),
    });
    rt.frame(0.02);
    assert!(
        rt.state
            .shared
            .borrow()
            .new_conversation_permissions_pending()
    );
    assert_eq!(
        rt.state.shared.borrow().new_conversation_permissions(),
        "autonomous"
    );
}

#[test]
fn native_preferences_close_requires_discard_consent_from_both_paths() {
    let shared = Rc::new(RefCell::new(Preferences::default()));
    shared.borrow_mut().fixture_locale("en");
    let request = Rc::new(CloseRequest::default());
    let mut state = Window::new(shared.clone(), Rc::new(Cell::new(false)))
        .with_close_request(request.clone(), None);
    state.memory_editor.fixture_dirty();
    let mut runtime = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(false, 1.0));
    // This is the same request the main-window Settings button enqueues.
    request.requested.set(true);
    runtime.update(|s, tx| {
        spec().poll.unwrap()(s, 0.0, tx);
    });
    runtime.frame(0.02);
    assert!(runtime.state.confirm_close.is_some());
    assert!(runtime.find("file-decision-cancel").is_some());
    let (x, y) = runtime.find("file-decision-cancel").unwrap();
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(0.02);
    assert!(runtime.state.confirm_close.is_none() && runtime.state.memory_editor.has_unsaved());
    // Rune calls its OS close hook after hiding; the draft is held until the parent reopens.
    assert!(runtime.state.retain_editor_on_native_close());
    let editor = request.reopen.borrow_mut().take().unwrap();
    let restored =
        Window::new(shared, Rc::new(Cell::new(false))).with_close_request(request, Some(editor));
    assert!(restored.confirm_close.is_some() && restored.memory_editor.has_unsaved());
    let mut runtime = Runtime::new(restored, view, chrome::WINDOW_SIZE, Env::new(false, 1.0));
    runtime.frame(0.02);
    let (x, y) = runtime.find("file-decision-confirm").unwrap();
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(0.02);
    assert!(!runtime.state.memory_editor.has_unsaved());
}

#[test]
fn native_preferences_guards_close_and_section_switch_for_memory_editor() {
    let shared = Rc::new(RefCell::new(Preferences::default()));
    shared.borrow_mut().fixture_locale("en");
    let request = Rc::new(CloseRequest::default());
    let mut state = Window::new(shared.clone(), Rc::new(Cell::new(false)))
        .with_close_request(request.clone(), None);
    // 1. Clean open editor with an in-flight Forget (busy, !has_unsaved) must block close and section switch.
    state
        .memory_editor
        .open(super::super::memory::review::Edit::fixture());
    state.memory_editor.mark_submitted();
    assert!(!state.memory_editor.has_unsaved());
    state.sync_close_guard(&shared.borrow());
    assert!(
        request.guard_close.get(),
        "in-flight memory delete must keep native close guard armed"
    );
    let mut runtime = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(false, 1.0));
    request.requested.set(true);
    runtime.update(|s, tx| {
        spec().poll.unwrap()(s, 0.0, tx);
    });
    assert!(
        !runtime.state.closing && runtime.state.confirm_close.is_none(),
        "in-flight memory delete must neither close Preferences nor prompt Discard"
    );
    runtime
        .state
        .select_nav_section(Section::Conversation.nav_key(), None);
    assert_eq!(
        runtime.state.section,
        Section::General,
        "section switch must be blocked during in-flight memory write"
    );
    assert!(
        !runtime
            .state
            .apply_requested_section(Section::Conversation, None),
        "programmatic section switch must be refused during in-flight memory write"
    );
    assert!(
        runtime.state.retain_editor_on_native_close(),
        "OS close during in-flight memory write must retain the editor"
    );
    let retained = request.reopen.borrow_mut().take().unwrap();
    let reopened = Window::new(shared.clone(), Rc::new(Cell::new(false)))
        .with_close_request(request.clone(), Some(retained));
    assert!(
        reopened.confirm_close.is_none() && reopened.memory_editor.shown(),
        "reopening a busy memory editor must not show Discard confirmation"
    );

    // 2. Unsaved memory draft must block section switch so review.suspend() cannot cause a false conflict.
    let mut unsaved = Window::new(shared.clone(), Rc::new(Cell::new(false)));
    unsaved.memory_editor.fixture_dirty();
    unsaved.select_nav_section(Section::Conversation.nav_key(), None);
    assert_eq!(unsaved.section, Section::General);
    assert!(!unsaved.apply_requested_section(Section::Conversation, None));

    // 3. Clean idle memory editor must close cleanly when switching away from General.
    let mut clean = Window::new(shared, Rc::new(Cell::new(false)));
    clean
        .memory_editor
        .open(super::super::memory::review::Edit::fixture());
    assert!(clean.memory_editor.shown());
    clean.select_nav_section(Section::Conversation.nav_key(), None);
    assert_eq!(clean.section, Section::Conversation);
    assert!(
        !clean.memory_editor.shown(),
        "clean memory editor must close when leaving General"
    );
}

#[test]
fn general_behavior_renders_seven_checkboxes_natively_and_hides_keep_awake_on_web() {
    let state = Window::default();
    {
        let mut prefs = state.shared.borrow_mut();
        prefs.fixture_locale("en");
        prefs.backend =
            Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    }
    let mut rt = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(false, 1.0));
    rt.frame(0.0);
    let tree = rt.accessibility_json();
    let expected = [
        (
            "behavior-showMessageTimeline",
            "Show the message timeline",
            true,
        ),
        (
            "behavior-scrollControlsInTimelineCorner",
            "Put the first/latest message arrows under the timeline",
            false,
        ),
        ("behavior-diffViewMode", "Split tool-call diffs", true),
        (
            "behavior-autoExpandActiveSubsessions",
            "Automatically expand subsessions",
            true,
        ),
        (
            "behavior-newConversationPermissions",
            "Autonomous permissions for new conversations",
            true,
        ),
        ("behavior-followUpBehavior", "Queue sent prompts", false),
        (
            "behavior-keepComputerAwake",
            "Keep the computer awake while CodeNomad is running",
            false,
        ),
    ];
    for (key, name, checked) in expected {
        let checkbox = node(&tree, key).unwrap_or_else(|| panic!("missing {key}"));
        assert_eq!(checkbox["role"], "check-box");
        assert_eq!(checkbox["name"], name);
        let states = checkbox["states"].as_array().unwrap();
        assert_eq!(
            states.contains(&Value::from("checked")),
            checked,
            "{key}: {states:?}"
        );
    }
    assert!(node(&tree, "behavior-help-autoExpandActiveSubsessions").is_some());
    assert!(node(&tree, "behavior-help-newConversationPermissions").is_some());
    assert!(node(&tree, "behavior-help-keepComputerAwake").is_some());

    rt.update(|_, tx| tx.focus("behavior-showMessageTimeline", true));
    rt.frame(0.02);
    rt.key(rune::KeyEvent {
        key: rune::Key::Text(" ".into()),
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    let tree = rt.accessibility_json();
    let timeline = node(&tree, "behavior-showMessageTimeline").unwrap();
    let states = timeline["states"].as_array().unwrap();
    assert!(
        states.contains(&Value::from("focused")),
        "pending toggle keeps focus: {states:?}"
    );
    assert!(
        states.contains(&Value::from("checked")),
        "authoritative value stays checked until confirmed: {states:?}"
    );
    assert!(rt.state.shared.borrow().general_toggle_pending(
        super::super::preferences::behavior::GeneralToggle::MessageTimeline
    ));
    rt.key(rune::KeyEvent {
        key: rune::Key::Tab,
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    rt.key(rune::KeyEvent {
        key: rune::Key::Tab,
        mods: rune::Mods {
            shift: true,
            ..Default::default()
        },
    });
    rt.frame(0.02);
    let tree = rt.accessibility_json();
    let states = node(&tree, "behavior-showMessageTimeline").unwrap()["states"]
        .as_array()
        .unwrap();
    assert!(
        states.contains(&Value::from("focused")),
        "Tab navigation still includes the pending checkbox: {states:?}"
    );
    let revision_before = rt.state.shared.borrow().revision;
    rt.key(rune::KeyEvent {
        key: rune::Key::Text(" ".into()),
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert_eq!(
        rt.state.shared.borrow().revision,
        revision_before,
        "a second press while pending must not restage the toggle"
    );

    struct WebCard {
        shared: Rc<RefCell<Preferences>>,
        behavior: super::super::behavior::General,
    }
    let shared = Rc::new(RefCell::new(Preferences::default()));
    {
        let mut prefs = shared.borrow_mut();
        prefs.fixture_locale("en");
        prefs.backend =
            Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    }
    let mut web_rt = Runtime::new(
        WebCard {
            shared,
            behavior: Default::default(),
        },
        |s, cx| {
            let prefs = s.shared.borrow();
            render_with(cx, &prefs, false, false, |_| {
                s.behavior
                    .view(&s.shared, false, |s: &mut WebCard| &mut s.behavior)
            })
        },
        chrome::WINDOW_SIZE,
        Env::new(false, 1.0),
    );
    web_rt.frame(0.0);
    let web_tree = web_rt.accessibility_json();
    for (key, _, _) in &expected[..6] {
        assert!(node(&web_tree, key).is_some(), "web missing {key}");
    }
    assert!(
        node(&web_tree, "behavior-keepComputerAwake").is_none(),
        "keepComputerAwake must stay native-only"
    );
    assert!(
        !web_tree
            .to_string()
            .contains("Keep the computer awake while CodeNomad is running")
    );
}

#[test]
fn conversation_preferences_render_presets_headers_and_all_21_rows_in_solid_order() {
    let state = Window::default();
    {
        let mut prefs = state.shared.borrow_mut();
        prefs.fixture();
        prefs.backend =
            Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    }
    let mut rt = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(false, 1.0));
    rt.frame(0.0);
    let (x, y) = rt.find("settings-conversation").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    for _ in 0..8 {
        rt.frame(0.02);
    }
    let tree = rt.accessibility_json();
    let mut headings = Vec::new();
    let mut columns = Vec::new();
    let mut rowheaders = Vec::new();
    let mut presets = Vec::new();
    fn collect(
        node: &serde_json::Value,
        headings: &mut Vec<String>,
        columns: &mut Vec<String>,
        rowheaders: &mut Vec<String>,
        presets: &mut Vec<(String, bool)>,
    ) {
        let role = node["role"].as_str().unwrap_or_default();
        let name = node["name"].as_str().unwrap_or_default();
        match role {
            "heading" if !name.is_empty() => headings.push(name.to_owned()),
            "column-header" => columns.push(name.to_owned()),
            "row-header" => rowheaders.push(name.to_owned()),
            "radio-button" if matches!(name, "Nothing" | "Minimal" | "Balanced" | "Everything") => {
                let checked = node["states"]
                    .as_array()
                    .is_some_and(|states| states.iter().any(|s| s == "checked"));
                presets.push((name.to_owned(), checked));
            }
            _ => {}
        }
        if let Some(children) = node["children"].as_array() {
            for child in children {
                collect(child, headings, columns, rowheaders, presets);
            }
        }
    }
    collect(
        &tree,
        &mut headings,
        &mut columns,
        &mut rowheaders,
        &mut presets,
    );
    assert!(
        headings.iter().any(|h| h == "Transcript detail presets"),
        "missing presets card heading: {headings:?}"
    );
    assert_eq!(columns, vec!["Item", "Default state"]);
    assert_eq!(
        presets,
        vec![
            ("Nothing".to_owned(), false),
            ("Minimal".to_owned(), false),
            ("Balanced".to_owned(), true),
            ("Everything".to_owned(), false),
        ]
    );
    let expected_rows = vec![
        "thinking",
        "Diagnostic",
        "Input",
        "Tokens",
        "System",
        "Tool groups",
        "shell",
        "read",
        "write",
        "edit",
        "patch",
        "webfetch",
        "websearch",
        "glob",
        "grep",
        "subagent",
        "execute",
        "skill",
        "question",
        "invalid",
        "Other",
    ];
    assert_eq!(rowheaders, expected_rows);
    let groups_key = "transcript-toolGroupVisibility-trigger";
    let groups_node = node(&tree, groups_key).unwrap();
    assert_eq!(groups_node["role"], "combo-box");
    let groups_row = groups_node.to_string();
    assert!(
        groups_row.contains("Tool groups") && groups_row.contains("Collapsed"),
        "{groups_row}"
    );
    assert_eq!(
        node(&tree, "transcript-read-trigger").unwrap()["role"],
        "combo-box"
    );
    // Enter opens the focused row picker and Tool groups offers Disabled.
    rt.update(|_, tx| tx.focus(groups_key, true));
    rt.frame(0.02);
    rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert_eq!(
        rt.state.transcript_picker.get(),
        Some(super::super::TranscriptRow::Groups)
    );
    let open_tree = rt.accessibility_json().to_string();
    assert!(
        open_tree.contains("Disabled"),
        "Tool groups must offer Disabled"
    );
    // A failed authoritative config read dismisses the open picker modal so Retry stays unobstructed.
    rt.update(|s, _| {
        s.shared.borrow_mut().fixture_config_read_failed(true);
    });
    rt.frame(0.02);
    assert_eq!(rt.state.transcript_picker.get(), None);
    rt.update(|s, _| {
        s.shared.borrow_mut().fixture_config_read_failed(false);
    });
    rt.frame(0.02);
    assert_eq!(rt.state.transcript_picker.get(), None);

    // ArrowRight on focused Balanced preset button must NOT activate or stage a preset change,
    // while Enter on focused Minimal preset button DOES activate Minimal.
    rt.update(|_, tx| tx.focus("transcript-preset-2", true));
    rt.frame(0.02);
    let balanced_rev = rt.state.shared.borrow().revision;
    rt.key(rune::KeyEvent {
        key: rune::Key::Right,
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert_eq!(rt.state.shared.borrow().revision, balanced_rev);
    assert_eq!(rt.state.shared.borrow().transcript_preset(), "balanced");

    rt.update(|_, tx| tx.focus("transcript-preset-1", true));
    rt.frame(0.02);
    rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert!(rt.state.shared.borrow().revision > balanced_rev);
    assert_eq!(
        rt.state
            .shared
            .borrow()
            .transcript_mode(super::super::TranscriptRow::Diagnostics, true),
        "collapsed"
    );

    // Reopen, then ConnectionLost (mark_transport_lost) clears the open picker and disables controls
    // until a post-outage config read revalidates authority.
    rt.update(|_, tx| tx.focus(groups_key, true));
    rt.frame(0.02);
    rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert_eq!(
        rt.state.transcript_picker.get(),
        Some(super::super::TranscriptRow::Groups)
    );
    rt.update(|s, _| {
        s.shared.borrow_mut().mark_transport_lost();
    });
    rt.frame(0.02);
    assert_eq!(rt.state.transcript_picker.get(), None);
    assert!(!rt.state.shared.borrow().transcript_ready());
    assert_eq!(
        rt.state.shared.borrow().transcript_error(),
        Some("remoteRestore.unreachable")
    );
    let offline_tree = rt.accessibility_json();
    let offline_text = offline_tree.to_string();
    assert!(
        offline_text.contains("\"role\":\"alert\"") && offline_text.contains("Server unavailable"),
        "transport_lost must render the connection error alert in Chat: {offline_text}"
    );
    fn has_button(node: &Value, name: &str) -> bool {
        (node["role"] == "button" && node["name"] == name)
            || node["children"]
                .as_array()
                .is_some_and(|children| children.iter().any(|child| has_button(child, name)))
    }
    assert!(
        has_button(&offline_tree, "Retry"),
        "transport_lost must render the Retry button in Chat: {offline_text}"
    );

    // BA79: preset grid places all preset tiles on a single row at wide desktop widths (>= 672 px
    // container, matching Solid `@container chat-settings (min-width: 42rem)`), and wraps into 2
    // columns at narrow desktop widths (760 px window -> < 672 px container).
    let preset_rect = |rt: &rune::Runtime<Window>, key: &str| {
        rt.elements()
            .iter()
            .find(|node| node.key.as_deref() == Some(key))
            .unwrap()
            .rect
    };
    let b0_wide = preset_rect(&rt, "transcript-preset-0");
    let b1_wide = preset_rect(&rt, "transcript-preset-1");
    let b2_wide = preset_rect(&rt, "transcript-preset-2");
    let b3_wide = preset_rect(&rt, "transcript-preset-3");
    assert!(
        (b0_wide[1] - b1_wide[1]).abs() < 1.0
            && (b0_wide[1] - b2_wide[1]).abs() < 1.0
            && (b0_wide[1] - b3_wide[1]).abs() < 1.0,
        "BA79: wide Chat preset grid must place all presets on one row: b0={b0_wide:?} b1={b1_wide:?} b2={b2_wide:?} b3={b3_wide:?}"
    );
    rt.set_viewport((760.0, 560.0), 1.0);
    for _ in 0..3 {
        rt.frame(0.02);
    }
    let b0_narrow = preset_rect(&rt, "transcript-preset-0");
    let b2_narrow = preset_rect(&rt, "transcript-preset-2");
    assert!(
        b2_narrow[1] > b0_narrow[1] + b0_narrow[3] * 0.5,
        "narrow Chat container (<672px) must keep presets in a 2-column grid: {b0_narrow:?} vs {b2_narrow:?}"
    );
}

#[test]
fn ba87_visiting_chat_settings_never_mutates_filters_and_reflects_hidden_thinking() {
    fn find_key<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
        if node["key"] == key {
            return Some(node);
        }
        node["children"]
            .as_array()?
            .iter()
            .find_map(|child| find_key(child, key))
    }

    let state = Window {
        section: Section::General,
        ..Window::default()
    };
    {
        let mut prefs = state.shared.borrow_mut();
        prefs.fixture();
        prefs.fixture_locale("en");
        prefs.fixture_transcript(serde_json::json!({
            "showThinkingBlocks": false,
            "thinkingBlocksExpansion": "expanded",
            "toolCallExpansionDefaults": {
                "preset": "custom",
                "thinking": "expanded",
                "tools": { "bash": "expanded", "read": "collapsed" }
            },
            "diagnosticsExpansion": "expanded",
            "toolInputsVisibility": "collapsed",
            "showUsageMetrics": false,
            "systemMessagesVisibility": "hidden",
            "toolGroupVisibility": "collapsed"
        }));
    }
    let rev_before = state.shared.borrow().revision;
    let mut rt = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(true, 1.0));
    crate::strings::with_locale("en", || {
        rt.frame(0.0);
        // Visit Chat via the navigation sidebar (simulating pointer/accessibility selection).
        let (cx, cy) = rt
            .find("settings-conversation")
            .expect("settings-conversation nav entry");
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        for _ in 0..3 {
            rt.frame(0.02);
        }
    });
    assert_eq!(rt.state.section, Section::Conversation);
    let prefs = rt.state.shared.borrow();
    assert_eq!(
        prefs.revision, rev_before,
        "BA87: simply visiting Settings > Chat must never mutate transcript preferences"
    );
    assert_eq!(
        prefs.transcript_mode(super::super::TranscriptRow::Thinking, false),
        "hidden",
        "BA87: open thread Thinking filter must remain hidden after visiting Chat"
    );
    assert_eq!(
        prefs.transcript_preset_display(),
        "custom",
        "BA87: active preset must stay Custom when visiting Chat"
    );
    drop(prefs);

    let tree = rt.accessibility_json();
    let thinking = find_key(&tree, "transcript-showThinkingBlocks-trigger")
        .expect("Thinking combobox in Settings > Chat");
    assert_eq!(
        thinking["value"].as_str(),
        Some("Hidden"),
        "BA87: Settings > Chat must display Thinking as Hidden (not Expanded): {thinking}"
    );
    // All 5 tiles including Custom must sit on a single row at wide desktop width (BA79).
    let preset_y = |key: &str| {
        rt.elements()
            .into_iter()
            .find(|node| node.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing {key}"))
            .rect[1]
    };
    let y0 = preset_y("transcript-preset-0");
    for idx in 1..5 {
        let yi = preset_y(&format!("transcript-preset-{idx}"));
        assert!(
            (yi - y0).abs() < 1.0,
            "BA79: 5-tile preset row must keep tile {idx} on row 1 (y0={y0}, y{idx}={yi})"
        );
    }
}

#[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
#[test]
fn initial_gallery_connect_shows_loading_until_real_failure() {
    let expected_loading = crate::strings::with_locale("en", || t("rune.loading"));
    let expected_error = crate::strings::with_locale("en", || t("rune.connect_error"));
    let (tx, rx) = codenomad_client::bounded(1);
    let mut state = Window::gallery_init();
    state.gallery_connect = Some(rx);
    let mut rt = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(true, 1.0));
    crate::strings::with_locale("en", || rt.frame(0.0));
    let loading_tree = rt.accessibility_json().to_string();
    assert!(
        loading_tree.contains("\"role\":\"status\"") && loading_tree.contains(expected_loading),
        "initial pending connect must render a loading status: {loading_tree}"
    );
    assert!(
        !loading_tree.contains("\"role\":\"alert\""),
        "initial pending connect must not show a false connection error alert: {loading_tree}"
    );

    // Once the initial connection attempt genuinely fails (None), poll_gallery_backend reports
    // a redraw and the next frame surfaces the connection error alert.
    crate::platform::block_on(async {
        let _ = tx.send(None).await;
    });
    assert!(rt.state.poll_gallery_backend());
    crate::strings::with_locale("en", || rt.frame(0.02));
    let failed_tree = rt.accessibility_json().to_string();
    assert!(
        failed_tree.contains("\"role\":\"alert\"") && failed_tree.contains(expected_error),
        "real initial connect failure must surface the connection error alert: {failed_tree}"
    );
}

#[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
#[test]
fn closed_gallery_channel_and_unverified_config_files_surface_error_alert() {
    let expected_error = crate::strings::with_locale("en", || t("rune.connect_error"));
    let (tx, rx) = codenomad_client::bounded(1);
    drop(tx);
    let mut state = Window::gallery_init();
    state.gallery_connect = Some(rx);
    let mut rt = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(true, 1.0));
    crate::strings::with_locale("en", || rt.frame(0.0));
    assert!(
        rt.state.poll_gallery_backend(),
        "dropped gallery sender must settle loading state"
    );
    crate::strings::with_locale("en", || rt.frame(0.02));
    let failed_tree = rt.accessibility_json().to_string();
    assert!(
        failed_tree.contains("\"role\":\"alert\"") && failed_tree.contains(expected_error),
        "closed gallery channel must surface connect error: {failed_tree}"
    );

    // Non-gallery ConfigFiles with an unverified backend must surface connect_error, not Loading.
    let mut unverified = Window::default();
    unverified.section = Section::ConfigFiles;
    {
        let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        backend.client.require_attestation();
        assert!(!crate::settings::ServerOwner::backend_verified(&backend));
        let mut prefs = unverified.shared.borrow_mut();
        prefs.fixture_locale("en");
        prefs.backend = Some(backend);
    }
    let mut cfg_rt = Runtime::new(unverified, view, chrome::WINDOW_SIZE, Env::new(true, 1.0));
    cfg_rt.frame(0.0);
    let cfg_tree = cfg_rt.accessibility_json().to_string();
    assert!(
        cfg_tree.contains("\"role\":\"alert\"") && cfg_tree.contains(expected_error),
        "unverified backend in ConfigFiles must not mask connect_error behind loading: {cfg_tree}"
    );
}

#[test]
fn ba84_sidecars_preserves_legacy_scale_and_ba78_narrow_pane_never_overflows() {
    // BA84: SideCars at WINDOW_MIN (760x560) keeps its untouched 34px submit button,
    // 44px section heading, and horizontal (unstacked) Name/Port form rows.
    let mut state = Window::default();
    state.section = Section::SideCars;
    {
        let mut prefs = state.shared.borrow_mut();
        prefs.fixture_locale("en");
    }
    let mut rt = Runtime::new(state, view, chrome::WINDOW_MIN, Env::new(true, 1.0));
    rt.frame(0.0);
    rt.frame(0.02);
    let elements = rt.elements();
    let submit = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("sidecars-form-submit"))
        .expect("sidecars-form-submit");
    assert!(
        submit.rect[3] >= 33.5,
        "BA84: SideCars primary submit button must keep 34px legacy height: {:?}",
        submit.rect
    );
    let name_field = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("sidecars-form-name"))
        .expect("sidecars-form-name");
    assert!(
        name_field.rect[0] > 320.0,
        "BA84: SideCars Name field must remain horizontal (not stacked) at 760px: {:?}",
        name_field.rect
    );
    assert!(
        !chrome::is_legacy_stacked(chrome::WINDOW_MIN.0),
        "BA84: legacy stacking threshold must remain <= 640px"
    );

    // BA78: 650px desktop window (390px pane beside 260px sidebar) stacks controls and bounds
    // account_picker_row + 3 icon buttons strictly inside the 390px pane.
    assert!(
        chrome::is_stacked(650.0),
        "BA78: 650px window with 260px sidebar must stack controls"
    );
    assert!(
        !chrome::is_stacked(1100.0),
        "BA78: 1100px desktop window stays horizontal"
    );
    let mut narrow_rt = Runtime::new(
        (),
        |_, cx| {
            rune_theme_codenomad::layout::render(cx, |_| {
                chrome::with_stacked(chrome::is_stacked(650.0), || {
                    let mut layers = Vec::new();
                    let picker = chrome::build_stacked_picker(
                        chrome::picker("acct", "Active account", &["long-account@example.test"])
                            .current(Some("long-account@example.test")),
                        &mut layers,
                    );
                    let actions = [
                        chrome::tool_icon_button("plus", "Add", false, |_: &mut (), _| {})
                            .key("acct-add"),
                        chrome::tool_icon_button("pencil", "Rename", false, |_: &mut (), _| {})
                            .key("acct-rename"),
                        chrome::tool_icon_button("trash", "Remove", false, |_: &mut (), _| {})
                            .key("acct-remove"),
                    ];
                    rune::col().full_width().child(chrome::account_picker_row(
                        "Active account",
                        picker,
                        actions,
                    ))
                })
            })
        },
        (360.0, 200.0),
        Env::new(true, 1.0),
    );
    narrow_rt.frame(0.0);
    for key in ["acct-trigger", "acct-add", "acct-rename", "acct-remove"] {
        let rect = narrow_rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing {key}"))
            .rect;
        assert!(
            rect[0] + rect[2] <= 360.5,
            "BA78: {key} must stay within 360px pane without horizontal overflow: {rect:?}"
        );
    }
}

#[test]
fn ba87_rapid_everything_then_custom_preserves_active_hidden_thinking() {
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let mut prefs = Preferences::default();
    prefs.backend = Some(backend.clone());
    prefs.fixture();
    prefs.fixture_transcript(serde_json::json!({
        "showThinkingBlocks": false,
        "thinkingBlocksExpansion": "expanded",
        "toolCallExpansionDefaults": {
            "preset": "custom",
            "thinking": "expanded",
            "tools": { "bash": "expanded", "read": "collapsed" }
        },
        "transcriptCustomPreset": {
            "showThinkingBlocks": true,
            "thinkingBlocksExpansion": "expanded",
            "toolCallExpansionDefaults": {
                "preset": "custom",
                "thinking": "expanded",
                "tools": { "bash": "expanded", "read": "collapsed" }
            }
        }
    }));
    let rev_before = prefs.revision;
    // Rapidly clicking Everything then Custom coalesces Everything out of the unsent queue:
    // the active custom profile stays unchanged (Thinking remains Hidden, not stale Expanded).
    prefs.set_transcript(None, "everything");
    prefs.set_transcript(None, "custom");
    assert!(
        prefs.revision > rev_before,
        "BA87 test must actually stage transcript batches into the pending queue"
    );
    assert_eq!(
        prefs.transcript_mode(super::super::TranscriptRow::Thinking, true),
        "hidden",
        "BA87: rapid Everything -> Custom must keep active custom Thinking hidden instead of reading stale transcriptCustomPreset"
    );

    // Conversely, when a row edit restores a named preset ("everything"), a subsequent queued
    // "custom" click restores the saved transcriptCustomPreset snapshot (matching patch_for).
    let mut prefs2 = Preferences::default();
    prefs2.backend = Some(backend.clone());
    prefs2.fixture();
    prefs2.fixture_transcript(serde_json::json!({
        "showThinkingBlocks": true,
        "thinkingBlocksExpansion": "expanded",
        "toolCallExpansionDefaults": {
            "preset": "everything",
            "thinking": "expanded",
            "tools": {
                "bash": "expanded",
                "read": "expanded",
                "edit": "expanded",
                "write": "expanded",
                "glob": "expanded",
                "grep": "expanded",
                "webfetch": "expanded",
                "task": "expanded",
                "question": "expanded",
                "todowrite": "expanded",
                "other": "expanded"
            }
        },
        "toolOutputExpansion": "expanded",
        "diagnosticsExpansion": "collapsed",
        "systemMessagesVisibility": "expanded",
        "toolGroupVisibility": "expanded",
        "toolInputsVisibility": "expanded",
        "showUsageMetrics": true,
        "usageMetricsExpansion": "expanded",
        "transcriptCustomPreset": {
            "showThinkingBlocks": false,
            "thinkingBlocksExpansion": "collapsed",
            "toolCallExpansionDefaults": {
                "preset": "custom",
                "thinking": "collapsed",
                "tools": { "bash": "collapsed", "read": "collapsed" }
            }
        }
    }));
    let rev2_before = prefs2.revision;
    prefs2.set_transcript(Some(super::super::TranscriptRow::Diagnostics), "expanded");
    prefs2.set_transcript(None, "custom");
    assert!(
        prefs2.revision > rev2_before,
        "BA87 test must stage row edit and custom preset into the pending queue"
    );
    assert_eq!(
        prefs2.transcript_mode(super::super::TranscriptRow::Thinking, true),
        "hidden",
        "BA87: restoring Everything via row edit then selecting Custom must preview saved transcriptCustomPreset"
    );

    // Grouped row edits staged onto a named preset ("balanced") without an explicit `tools` table
    // must materialize unedited tool defaults locally instead of falling back to `expanded`.
    let mut prefs3 = Preferences::default();
    prefs3.backend = Some(backend);
    prefs3.fixture();
    prefs3.fixture_transcript(serde_json::json!({
        "showThinkingBlocks": false,
        "toolCallExpansionDefaults": {
            "preset": "balanced"
        },
        "toolOutputExpansion": "expanded"
    }));
    let rev3_before = prefs3.revision;
    prefs3.set_transcript(Some(super::super::TranscriptRow::Thinking), "expanded");
    prefs3.set_transcript(Some(super::super::TranscriptRow::Tool("bash")), "collapsed");
    assert!(
        prefs3.revision > rev3_before,
        "BA87 test must stage grouped row edits into the pending queue"
    );
    assert_eq!(
        prefs3.transcript_mode(super::super::TranscriptRow::Thinking, true),
        "expanded"
    );
    assert_eq!(
        prefs3.transcript_mode(super::super::TranscriptRow::Tool("bash"), true),
        "collapsed"
    );
    assert_eq!(
        prefs3.transcript_mode(super::super::TranscriptRow::Tool("read"), true),
        "collapsed",
        "BA87: grouped row edits from balanced without explicit tools must preserve implicit read=collapsed default"
    );
}
