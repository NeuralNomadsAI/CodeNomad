use super::*;

#[test]
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
fn floating_preview_leaves_the_conversation_returns_on_toggle_and_closing_it_closes_the_preview() {
    let mut s = test_state();
    s.preview.sessions.insert(
        direct(),
        SessionPreview::new(DEFAULT_PREVIEW_URL.into(), false),
    );
    let mut rt = Runtime::new(
        s,
        |s, cx| layout::render(cx, |_| with_locale("en", || view::view(s))),
        (960.0, 640.0),
        Env::new(true, 1.0),
    );
    rt.update(toggle_active_session);
    rt.update(detached::detach_active);
    assert!(detached::is_detached(&rt.state, &direct()));
    assert!(
        !is_showing_for_active_session(&rt.state),
        "the main window shows the conversation"
    );
    assert!(rt.state.preview.sessions[&direct()].open);

    // The session header's preview toggle brings it back into the main window.
    rt.update(toggle_active_session);
    assert!(!detached::is_detached(&rt.state, &direct()));
    assert!(is_showing_for_active_session(&rt.state));

    // Closing the floating window closes the preview.
    rt.update(detached::detach_active);
    let state = std::mem::replace(&mut rt.state, test_state());
    let mut floating = Runtime::new(
        state,
        |s, cx| with_locale("en", || detached::view(s, cx)),
        (960.0, 640.0),
        Env::new(true, 1.0),
    );
    floating.frame(0.0);
    let tree = floating.accessibility_json().to_string();
    assert!(tree.contains("Dock in conversation"), "{tree}");
    floating.update(detached::closed);
    assert!(!detached::is_detached(&floating.state, &direct()));
    assert!(!floating.state.preview.sessions[&direct()].open);
    assert!(!is_showing_for_active_session(&floating.state));
}

#[test]
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
fn closing_a_tab_closes_its_page_only_floating_included() {
    let mut s = test_state();
    s.preview.sessions.insert(
        direct(),
        SessionPreview::new(DEFAULT_PREVIEW_URL.into(), false),
    );
    let mut rt = Runtime::new(
        s,
        |s, cx| layout::render(cx, |_| with_locale("en", || view::view(s))),
        (960.0, 640.0),
        Env::new(true, 1.0),
    );
    let other = PreviewKey::new("other", "direct-session");
    rt.update(toggle_active_session);
    rt.update(detached::detach_active);
    rt.update(|s, tx| open_session_preview(s, "direct-session", "other", None, tx));
    rt.update(|s, _| on_tab_closed(s, "other"));
    assert!(detached::is_detached(&rt.state, &direct()));
    assert!(!rt.state.preview.sessions.contains_key(&other));

    rt.update(|s, tx| open_session_preview(s, "direct-session", "other", None, tx));
    rt.update(|s, _| on_tab_closed(s, "direct"));
    assert!(!detached::is_detached(&rt.state, &direct()));
    assert!(!rt.state.preview.sessions.contains_key(&direct()));
    assert!(rt.state.preview.sessions[&other].open);
}

#[test]
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
fn hidden_or_minimized_previews_do_not_request_idle_native_wake() {
    // Pure gating matrix: docked requires active + showing + unoccluded + visible; detached requires visible.
    assert!(should_wake_native(true, true, false, true, false));
    assert!(!should_wake_native(true, false, false, true, false));
    assert!(!should_wake_native(true, true, true, true, false));
    assert!(!should_wake_native(true, true, false, false, false));
    assert!(should_wake_native(false, false, true, false, true));
    assert!(!should_wake_native(false, false, false, false, false));

    // Detached preview with a hidden/unready window never triggers native idle wake.
    let mut s = test_state();
    s.preview.sessions.insert(
        direct(),
        SessionPreview::new(DEFAULT_PREVIEW_URL.into(), false),
    );
    let mut rt = Runtime::new(
        s,
        |s, cx| layout::render(cx, |_| with_locale("en", || view::view(s))),
        (960.0, 640.0),
        Env::new(true, 1.0),
    );
    rt.update(toggle_active_session);
    rt.update(detached::detach_active);
    assert!(detached::is_detached(&rt.state, &direct()));
    assert!(!detached::is_native_visible(&rt.state));
    assert!(!needs_native_wake(&rt.state));
}

#[test]
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
fn detached_preview_follows_project_lifetime_and_localizes_errors() {
    let mut s = test_state();
    let mut l = crate::launcher::Launcher::fixture();
    l.connection = Some(Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    l.project = Some(crate::catalog::Project {
        id: "ws-1".into(),
        path: "/repo-1".into(),
        temporary: false,
    });
    s.screen = crate::Screen::Chat {
        launcher: Some(Box::new(l)),
    };
    s.preview.sessions.insert(
        direct(),
        SessionPreview::new(DEFAULT_PREVIEW_URL.into(), false),
    );
    let mut rt = Runtime::new(
        s,
        |s, cx| layout::render(cx, |_| with_locale("en", || view::view(s))),
        (960.0, 640.0),
        Env::new(true, 1.0),
    );
    rt.update(toggle_active_session);
    rt.update(detached::detach_active);
    assert!(detached::is_detached(&rt.state, &direct()));

    // Invalid URL errors on a detached preview follow app_locale rather than English fallback.
    let fr_invalid = strings::with_locale("fr", || {
        strings::t("sessionPreview.open.invalidUrl").to_owned()
    });
    let en_invalid = strings::with_locale("en", || {
        strings::t("sessionPreview.open.invalidUrl").to_owned()
    });
    assert_ne!(fr_invalid, en_invalid);
    crate::settings::fixture_settings(&rt.state, serde_json::json!({ "locale": "fr" }));
    assert_eq!(crate::settings::app_locale(&rt.state), "fr");
    rt.update(|s, tx| open_session_preview(s, "direct-session", "direct", Some("ftp://bad"), tx));
    assert_eq!(
        rt.state
            .preview
            .sessions
            .get(&direct())
            .and_then(|entry| entry.error.as_deref()),
        Some(fr_invalid.as_str())
    );

    // Switching the owning tab to a different project closes the detached preview.
    rt.state.screen.launcher_mut().unwrap().project = Some(crate::catalog::Project {
        id: "ws-2".into(),
        path: "/repo-2".into(),
        temporary: false,
    });
    detached::sync_authority(&mut rt.state);
    assert!(
        !detached::is_detached(&rt.state, &direct()),
        "switching project on the owning tab must close its detached preview"
    );
    assert!(!rt.state.preview.sessions[&direct()].open);

    // The empty conversation in the same project keeps the detached preview.
    rt.state.screen.launcher_mut().unwrap().project = Some(crate::catalog::Project {
        id: "ws-1".into(),
        path: "/repo-1".into(),
        temporary: false,
    });
    rt.update(toggle_active_session);
    rt.update(detached::detach_active);
    assert!(detached::is_detached(&rt.state, &direct()));
    if let crate::Screen::Chat { launcher: Some(l) } =
        std::mem::replace(&mut rt.state.screen, crate::Screen::Chat { launcher: None })
    {
        rt.state.screen = crate::Screen::Launcher(l);
    }
    detached::sync_authority(&mut rt.state);
    assert!(detached::is_detached(&rt.state, &direct()));
    assert!(rt.state.preview.sessions[&direct()].open);

    rt.state.screen.launcher_mut().unwrap().project = None;
    detached::sync_authority(&mut rt.state);
    assert!(
        !detached::is_detached(&rt.state, &direct()),
        "leaving the owning project must close the detached preview"
    );
}
