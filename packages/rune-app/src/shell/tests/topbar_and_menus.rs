use super::*;

#[test]
fn topbar_shows_three_icon_actions_on_desktop_and_touch_and_gates_remote_by_capability() {
    fn french(s: &State, cx: &mut Cx<State>) -> El {
        strings::with_locale("fr", || crate::view(s, cx))
    }
    let locales: [(&str, fn(&State, &mut Cx<State>) -> El); 3] =
        [("en", english), ("fr", french), ("he", hebrew)];
    for touch in [false, true] {
        for (locale, render_fn) in locales {
            let mut state = init();
            fixture(&mut state);
            state.shell.touch_override = touch;
            let project = state.screen.launcher().unwrap().project.clone().unwrap();
            state.workspace = Some(crate::workspace::Ui::new());
            crate::workspace::opened(&mut state, &project);
            let size = if touch {
                (900.0, 844.0)
            } else {
                (1400.0, 900.0)
            };
            let mut rt = Runtime::new(state, render_fn, size, Env::new(false, 1.0));
            settle(&mut rt);

            let elements = rt.elements();
            let find_el = |key: &str| {
                elements
                    .iter()
                    .find(|e| e.key.as_deref() == Some(key))
                    .unwrap_or_else(|| panic!("missing {key} (touch={touch}, locale={locale})"))
            };
            let settings = find_el("open-preferences");
            let bell = find_el("notification-history-toggle");
            let remote = find_el("open-remote-control");
            let expected_settings = strings::with_locale(locale, || strings::t("settings.title"));
            let expected_settings_help =
                strings::with_locale(locale, || strings::t("settings.open.title"));
            let expected_bell = strings::with_locale(locale, || strings::t("toastHistory.title"));
            let expected_remote =
                strings::with_locale(locale, || strings::t("instanceTabs.remote.ariaLabel"));
            let expected_remote_help =
                strings::with_locale(locale, || strings::t("instanceTabs.remote.title"));
            assert_eq!(settings.label.as_deref(), Some(expected_settings));
            assert_eq!(settings.help.as_deref(), Some(expected_settings_help));
            assert_eq!(bell.label.as_deref(), Some(expected_bell));
            assert_eq!(remote.label.as_deref(), Some(expected_remote));
            assert_eq!(remote.help.as_deref(), Some(expected_remote_help));
            assert!(
                !elements
                    .iter()
                    .any(|e| e.text.as_deref() == Some(expected_settings)),
                "topbar Settings must be an icon button without text label ({locale})"
            );

            // Clicking the bell toggles notification history and active expanded state.
            click(&mut rt, "notification-history-toggle");
            assert!(crate::shell::notifications::history_open(&rt.state));
            click(&mut rt, "notification-history-close");
            assert!(!crate::shell::notifications::history_open(&rt.state));
        }
    }

    // Attested backend capabilities gate the Remote Control icon like Solid hostSupports().
    #[cfg(not(target_arch = "wasm32"))]
    {
        use std::{
            io::{Read, Write},
            net::TcpListener,
            thread,
        };
        let attest_with = |caps_json: &'static str| -> crate::backend::Backend {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let handle = thread::spawn(move || {
                if let Ok((mut stream, _)) = listener.accept() {
                    let mut buf = [0u8; 1024];
                    let _ = stream.read(&mut buf);
                    let body = format!(
                        r#"{{"serverId":"srv-topbar","apiContract":1,"capabilities":{caps_json}}}"#
                    );
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(reply.as_bytes());
                }
            });
            let backend =
                crate::backend::Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
            let ok = crate::platform::block_on(backend.attest_server()).is_ok();
            let _ = handle.join();
            assert!(ok);
            backend
        };

        for (caps, expected_visible) in [(r#"[]"#, false), (r#"["remote-control"]"#, true)] {
            let backend = attest_with(caps);
            let mut state = init();
            fixture(&mut state);
            state.screen.launcher_mut().unwrap().connection = Some(backend);
            let project = state.screen.launcher().unwrap().project.clone().unwrap();
            state.workspace = Some(crate::workspace::Ui::new());
            crate::workspace::opened(&mut state, &project);
            let mut rt = Runtime::new(state, english, (1200.0, 800.0), Env::new(false, 1.0));
            settle(&mut rt);
            assert!(rt.find("open-preferences").is_some());
            assert!(rt.find("notification-history-toggle").is_some());
            assert_eq!(rt.find("open-remote-control").is_some(), expected_visible);
            #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
            if expected_visible {
                click(&mut rt, "open-remote-control");
                assert_eq!(
                    crate::settings::preferences_requested(&rt.state),
                    Some("remote")
                );
            }
        }
    }
}

#[test]
fn tab_strip_uses_short_project_basename_and_new_tab_label() {
    fn french(s: &State, cx: &mut Cx<State>) -> El {
        strings::with_locale("fr", || crate::view(s, cx))
    }

    let mut state = init();
    fixture(&mut state);
    let synthetic = crate::catalog::Project {
        id: "proj-syn".into(),
        path: r"D:\cn-cargo\android-native\serve-profile\synthetic".into(),
        temporary: false,
    };
    let mut ui = crate::workspace::Ui::new();
    ui.mark_ready();
    state.workspace = Some(ui);
    crate::workspace::opened(&mut state, &synthetic);
    let mut rt = Runtime::new(state, french, (1024.0, 768.0), Env::new(true, 1.0));
    rt.update(|s, tx| crate::workspace::new_tab(s, tx));
    settle(&mut rt);

    let elements = rt.elements();
    // A13: blank tab carries localized "Nouvel onglet" rather than "Nouvelle instance".
    assert!(
        elements
            .iter()
            .any(|el| el.role == "tab" && el.label.as_deref() == Some("Nouvel onglet")),
        "A13: blank tab must use newTab.title ('Nouvel onglet')"
    );
    // B1: project tab displays short folder name "synthetic" with full path tooltip.
    let project_tab = elements
        .iter()
        .find(|el| el.role == "tab" && el.label.as_deref() == Some("synthetic"))
        .expect("B1: project tab must show short folder name 'synthetic'");
    assert_eq!(
        project_tab.help.as_deref(),
        Some(r"D:\cn-cargo\android-native\serve-profile\synthetic")
    );

    // At phone width the horizontal strip becomes the compact project picker.
    rt.set_viewport((411.0, 914.0), 1.0);
    settle(&mut rt);
    let compact = rt.elements();
    assert!(
        compact.iter().any(|el| {
            el.key.as_deref() == Some(rune_theme_codenomad::tabs::PICKER_TRIGGER)
                && el.role == "combobox"
        }),
        "phone viewport must render the compact project tab picker"
    );
}

#[test]
fn ba14_ba12_ba15_ba16_titlebar_menus_dismiss_without_blocking_sessions_and_drive_zoom() {
    let mut state = init();
    fixture(&mut state);
    let project = state.screen.launcher().unwrap().project.clone().unwrap();
    state.workspace = Some(crate::workspace::Ui::new());
    crate::workspace::connected(&mut state);
    crate::workspace::opened(&mut state, &project);
    state.screen.launcher_mut().unwrap().connection =
        Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    state.screen.launcher_mut().unwrap().sessions = vec![
        crate::catalog::Session {
            id: "sess-a".into(),
            title: "Session Alpha".into(),
        },
        crate::catalog::Session {
            id: "sess-b".into(),
            title: "Session Beta".into(),
        },
    ];
    let mut rt = Runtime::new(state, english, (1400.0, 900.0), Env::new(false, 1.0));
    rt.on_key =
        Some(|s, event, tx| strings::with_locale("en", || crate::shell::keys(s, event, tx)));
    settle(&mut rt);

    // BA15: keyboard zoom shortcuts work across platforms (Ctrl on Windows/Linux, Cmd on macOS).
    let primary = Mods {
        ctrl: !cfg!(target_os = "macos"),
        cmd: true,
        logo: cfg!(target_os = "macos"),
        ..Mods::default()
    };
    rt.key(KeyEvent {
        key: Key::Command('='),
        mods: primary,
    });
    settle(&mut rt);
    assert!(
        (rt.state.ui_zoom - 1.1).abs() < 1e-3,
        "Ctrl+= must zoom in to 1.1, got {}",
        rt.state.ui_zoom
    );
    rt.key(KeyEvent {
        key: Key::Command('-'),
        mods: primary,
    });
    settle(&mut rt);
    assert!(
        (rt.state.ui_zoom - 1.0).abs() < 1e-3,
        "Ctrl+- must zoom back to 1.0, got {}",
        rt.state.ui_zoom
    );
    rt.key(KeyEvent {
        key: Key::Command('='),
        mods: primary,
    });
    settle(&mut rt);
    rt.key(KeyEvent {
        key: Key::Command('0'),
        mods: primary,
    });
    settle(&mut rt);
    assert!(
        (rt.state.ui_zoom - 1.0).abs() < 1e-3,
        "Ctrl+0 must reset zoom to 1.0, got {}",
        rt.state.ui_zoom
    );

    if !cfg!(any(target_os = "windows", target_os = "linux")) {
        return;
    }

    // BA14 + BA16: open View menu (in-window, never Win32 TrackPopupMenu), check its items,
    // dismiss without selecting via Escape and then via outside click, then click a session row.
    click(&mut rt, "window.menu.view");
    assert!(
        rt.popup_menu().is_none(),
        "BA14 must never leave a host popup menu active"
    );
    for key in [
        "titlebar-menu-left",
        "titlebar-menu-right",
        "titlebar-menu-timeline",
        "titlebar-menu-reload",
        "titlebar-menu-force-reload",
        "titlebar-menu-devtools",
        "titlebar-menu-reset-zoom",
        "titlebar-menu-zoom-in",
        "titlebar-menu-zoom-out",
        "titlebar-menu-fullscreen",
    ] {
        assert!(rt.find(key).is_some(), "BA16 View menu must contain {key}");
    }
    let view_tree = rt.accessibility_json();
    let devtools_node = crate::test_ui::find_node(&view_tree, "titlebar-menu-devtools")
        .expect("BA16 View menu must expose titlebar-menu-devtools in accessibility tree");
    assert!(
        !devtools_node["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|state| state == "disabled")),
        "BA16 View -> Developer Tools must be enabled on Windows and Linux: {devtools_node}"
    );
    assert!(
        rt.find("titlebar-menu-palette").is_none(),
        "BA16 Command Palette must live under Window, not View"
    );
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert!(
        rt.find("titlebar-menu-popover").is_none(),
        "Escape must close titlebar menu"
    );

    // BA15 via View menu Zoom In.
    click(&mut rt, "window.menu.view");
    click(&mut rt, "titlebar-menu-zoom-in");
    assert!(
        (rt.state.ui_zoom - 1.1).abs() < 1e-3,
        "BA15 View -> Zoom In must increment ui_zoom to 1.1, got {}",
        rt.state.ui_zoom
    );

    // BA16: verify File, Window, Help menus structure.
    click(&mut rt, "window.menu.file");
    for key in [
        "titlebar-menu-open-folder",
        "titlebar-menu-open-terminal",
        "titlebar-menu-open-in",
        "titlebar-menu-quit",
    ] {
        assert!(rt.find(key).is_some(), "BA16 File menu must contain {key}");
    }
    assert!(
        rt.find("titlebar-menu-new").is_none(),
        "BA16 New Instance must live under Window, not File"
    );
    // BA14 keyboard nav: Left/Right switches top-level menus without losing popover focus.
    rt.key(KeyEvent {
        key: Key::Right,
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert!(
        rt.find("titlebar-menu-undo").is_some(),
        "Right arrow from File must switch to Edit menu"
    );
    rt.key(KeyEvent {
        key: Key::Left,
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert!(
        rt.find("titlebar-menu-open-in").is_some(),
        "Left arrow from Edit must return to File menu while keeping focus in popover"
    );
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    settle(&mut rt);
    click(&mut rt, "window.menu.window");
    for key in [
        "titlebar-menu-new-window",
        "titlebar-menu-new",
        "titlebar-menu-palette",
        "titlebar-menu-minimize",
        "titlebar-menu-maximize",
        "titlebar-menu-window-close",
    ] {
        assert!(
            rt.find(key).is_some(),
            "BA16 Window menu must contain {key}"
        );
    }
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    settle(&mut rt);
    click(&mut rt, "window.menu.help");
    for key in [
        "titlebar-menu-help",
        "titlebar-menu-sponsor",
        "titlebar-menu-get-updates",
        "titlebar-menu-about",
    ] {
        assert!(rt.find(key).is_some(), "BA16 Help menu must contain {key}");
    }
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    settle(&mut rt);

    // BA16: Edit Undo/Redo enablement and execution on composer TextEdit history.
    rt.update(|s, _| s.show_chat());
    settle(&mut rt);
    rt.update(|s, tx| {
        s.draft = rune::edit::TextEdit::new("");
        s.draft.insert("hello");
        tx.focus("composer", false);
    });
    settle(&mut rt);
    click(&mut rt, "window.menu.edit");
    click(&mut rt, "titlebar-menu-undo");
    assert_eq!(rt.state.draft.text, "", "BA16 Edit Undo must revert insert");
    click(&mut rt, "window.menu.edit");
    click(&mut rt, "titlebar-menu-redo");
    assert_eq!(
        rt.state.draft.text, "hello",
        "BA16 Edit Redo must restore undone insert"
    );

    // BA14: open View menu, dismiss by clicking outside, then switch sessions cleanly.
    click(&mut rt, "window.menu.view");
    assert!(rt.find("titlebar-menu-popover").is_some());
    rt.pointer_down(900.0, 500.0);
    rt.pointer_up(900.0, 500.0);
    settle(&mut rt);
    assert!(
        rt.find("titlebar-menu-popover").is_none(),
        "outside click must close titlebar menu"
    );
    assert!(
        !rt.state.screen.launcher().unwrap().pending,
        "launcher must start idle before clicking another session"
    );
    click(&mut rt, "session-sess-b");
    assert!(
        rt.state.screen.launcher().unwrap().pending,
        "BA14 clicking a session after dismissing View menu must dispatch session switch"
    );
}
