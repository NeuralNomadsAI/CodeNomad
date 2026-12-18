use super::*;

#[test]
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
fn floating_preview_leaves_the_conversation_returns_on_toggle_and_closing_it_closes_the_preview() {
    let mut s = test_state();
    s.preview.sessions.insert(
        "direct-session".into(),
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
    assert!(detached::is_detached(&rt.state, "direct-session"));
    assert!(
        !is_showing_for_active_session(&rt.state),
        "the main window shows the conversation"
    );
    assert!(rt.state.preview.owners.get("direct-session").is_some());

    // The session header's preview toggle brings it back into the main window.
    rt.update(toggle_active_session);
    assert!(!detached::is_detached(&rt.state, "direct-session"));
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
    assert!(!detached::is_detached(&floating.state, "direct-session"));
    assert!(
        floating
            .state
            .preview
            .owners
            .get("direct-session")
            .is_none()
    );
    assert!(!is_showing_for_active_session(&floating.state));
}

#[test]
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
fn another_tab_takes_a_floating_preview_only_through_the_revision_checked_transfer() {
    let mut s = test_state();
    s.preview.sessions.insert(
        "direct-session".into(),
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
    let revision = rt
        .state
        .preview
        .owners
        .get("direct-session")
        .unwrap()
        .revision;

    // Without the owner's revision another tab neither navigates nor takes the floating view.
    rt.update(|s, tx| open_session_preview(s, "direct-session", "other", None, None, tx));
    assert!(detached::is_detached(&rt.state, "direct-session"));
    let owner = |s: &State| {
        s.preview
            .owners
            .get("direct-session")
            .unwrap()
            .instance_id
            .clone()
    };
    assert_eq!(owner(&rt.state), "direct");

    // "Open here" transfers ownership and retires the floating window.
    rt.update(move |s, tx| {
        open_session_preview(s, "direct-session", "other", None, Some(revision), tx)
    });
    assert!(!detached::is_detached(&rt.state, "direct-session"));
    assert_eq!(owner(&rt.state), "other");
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
        "direct-session".into(),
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
    assert!(detached::is_detached(&rt.state, "direct-session"));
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
        "direct-session".into(),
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
    assert!(detached::is_detached(&rt.state, "direct-session"));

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
    rt.update(|s, tx| {
        open_session_preview(s, "direct-session", "direct", Some("ftp://bad"), None, tx)
    });
    assert_eq!(
        rt.state
            .preview
            .sessions
            .get("direct-session")
            .and_then(|entry| entry.error.as_deref()),
        Some(fr_invalid.as_str())
    );

    // Switching the owning tab to a different project closes the detached preview and releases ownership.
    rt.state.screen.launcher_mut().unwrap().project = Some(crate::catalog::Project {
        id: "ws-2".into(),
        path: "/repo-2".into(),
        temporary: false,
    });
    detached::sync_authority(&mut rt.state);
    assert!(
        !detached::is_detached(&rt.state, "direct-session"),
        "switching project on the owning tab must close its detached preview"
    );
    assert!(rt.state.preview.owners.get("direct-session").is_none());

    // The empty conversation in the same project keeps the detached preview.
    rt.state.screen.launcher_mut().unwrap().project = Some(crate::catalog::Project {
        id: "ws-1".into(),
        path: "/repo-1".into(),
        temporary: false,
    });
    rt.update(toggle_active_session);
    rt.update(detached::detach_active);
    assert!(detached::is_detached(&rt.state, "direct-session"));
    if let crate::Screen::Chat { launcher: Some(l) } =
        std::mem::replace(&mut rt.state.screen, crate::Screen::Chat { launcher: None })
    {
        rt.state.screen = crate::Screen::Launcher(l);
    }
    detached::sync_authority(&mut rt.state);
    assert!(detached::is_detached(&rt.state, "direct-session"));
    assert!(rt.state.preview.owners.get("direct-session").is_some());

    rt.state.screen.launcher_mut().unwrap().project = None;
    detached::sync_authority(&mut rt.state);
    assert!(
        !detached::is_detached(&rt.state, "direct-session"),
        "leaving the owning project must close the detached preview"
    );
}

#[test]
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
fn detached_preview_exposes_viewport_picker_and_tracks_compact_width() {
    let mut s = test_state();
    s.preview.sessions.insert(
        "direct-session".into(),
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
    let state = std::mem::replace(&mut rt.state, test_state());

    let mut floating = Runtime::new(
        state,
        |s, cx| with_locale("en", || detached::view(s, cx)),
        (480.0, 640.0),
        Env::new(true, 1.0),
    );
    floating.frame(0.0);
    floating.frame(0.01);
    let elements = floating.elements();
    let back = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("web-preview-back"))
        .expect("back button");
    let address = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("web-preview-address"))
        .expect("address field");
    assert!(
        address.rect[1] >= back.rect[1] + back.rect[3] - 1.0,
        "480px detached preview must stack the address row below navigation controls in compact mode: back={:?} address={:?}",
        back.rect,
        address.rect
    );
    let (x, y) = floating
        .find("web-preview-viewport-picker-trigger")
        .expect("detached preview must expose viewport picker");
    floating.pointer_down(x, y);
    floating.pointer_up(x, y);
    floating.frame(0.02);
    assert!(
        floating
            .state
            .preview
            .detached
            .as_ref()
            .is_some_and(|d| d.viewport_picker_open)
    );
    let label = with_locale("en", || crate::strings::t("browserFrame.viewport.mobile"));
    let option = floating
        .elements()
        .into_iter()
        .find(|el| el.role == "option" && el.label.as_deref() == Some(label))
        .expect("mobile viewport option");
    let [ox, oy, ow, oh] = option.rect;
    floating.pointer_down(ox + ow / 2.0, oy + oh / 2.0);
    floating.pointer_up(ox + ow / 2.0, oy + oh / 2.0);
    floating.frame(0.03);
    assert_eq!(
        floating.state.preview.sessions["direct-session"].viewport,
        viewport_picker::Preset::Mobile
    );
    assert!(
        floating
            .state
            .preview
            .detached
            .as_ref()
            .is_some_and(|d| !d.viewport_picker_open)
    );
}
