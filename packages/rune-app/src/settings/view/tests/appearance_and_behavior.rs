use super::*;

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
    assert!(!super::super::super::effective_contrast(
        prefs.contrast(),
        true
    ));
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
fn general_behavior_shows_device_preferences_and_hides_keep_awake_on_web() {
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
            "behavior-openLinksExternally",
            "Open links outside CodeNomad by default",
            false,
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
        super::super::super::preferences::behavior::GeneralToggle::MessageTimeline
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
        behavior: super::super::super::behavior::General,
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
                let server = crate::settings::tab_server::Slot {
                    selector: None,
                    prefs: Ok(s.shared.clone()),
                };
                rune::col().children(s.behavior.view(
                    &s.shared,
                    server,
                    false,
                    |s: &mut WebCard| &mut s.behavior,
                ))
            })
        },
        chrome::WINDOW_SIZE,
        Env::new(false, 1.0),
    );
    web_rt.frame(0.0);
    let web_tree = web_rt.accessibility_json();
    for (key, _, _) in &expected[..expected.len() - 1] {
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
