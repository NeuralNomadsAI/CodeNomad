use super::*;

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
fn regional_settings_switch_is_enabled_unchecked_with_keyboard_help() {
    fn find_switch(tree: &Value) -> Option<&Value> {
        if tree["role"] == "check-box" && tree["name"] == "Use system regional settings" {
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
    rt.update(|_, tx| tx.focus("advanced-help-useSystemRegionalSettings", true));
    rt.frame(0.02);
    rt.key(rune::KeyEvent {
        key: rune::Key::Text(" ".into()),
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert!(rt.state.advanced_help == Some(crate::settings::advanced::Toggle::RegionalSettings));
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
