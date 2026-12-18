use super::*;

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn native_guest_never_covers_the_area_outside_its_scrolling_session() {
    let stack = [20.0, 90.0, 400.0, 56.0];
    assert_eq!(
        clip_to_stack([25.0, 75.0, 300.0, 40.0], stack),
        Some([25.0, 90.0, 300.0, 25.0])
    );
    assert_eq!(clip_to_stack([25.0, 50.0, 300.0, 40.0], stack), None);
}

#[test]
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
fn failed_native_preview_has_no_inert_navigation_and_can_close() {
    let mut rt = Runtime::new(
        test_state(),
        |s, cx| layout::render(cx, |_| with_locale("en", || view::view(s))),
        (960.0, 640.0),
        Env::new(true, 1.0),
    );
    rt.update(toggle_active_session);
    rt.frame(0.0);
    assert!(rt.state.preview.unavailable_key().is_some());
    assert!(rt.find("web-preview-go").is_none());
    assert!(rt.find("web-preview-refresh").is_none());
    let (x, y) = rt.find("web-preview-close").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.01);
    assert!(!is_showing_for_active_session(&rt.state));
}

#[test]
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
fn unavailable_session_preview_offers_external_open_for_direct_urls_and_fits_narrow_pane() {
    let mut rt = Runtime::new(
        test_state(),
        |s, cx| layout::render(cx, |_| with_locale("fr", || view::view(s))),
        (260.0, 500.0),
        Env::new(true, 1.0),
    );
    rt.update(toggle_active_session);
    rt.frame(0.0);
    assert!(rt.state.preview.unavailable_key().is_some());
    assert!(
        rt.find("web-preview-open-external-fallback").is_some(),
        "direct session preview fallback must offer Open in external browser"
    );
    for el in rt.elements() {
        assert!(
            el.rect[0] + el.rect[2] <= 261.0,
            "narrow fallback card must not overflow 260px pane: {:?} ({:?})",
            el.key,
            el.rect
        );
    }

    // Restricted (proxied) session previews must keep their content URL confined.
    let mut restricted = test_state();
    let mut restricted_entry = SessionPreview::new(DEFAULT_PREVIEW_URL.into(), true);
    restricted_entry.proxy_token = Some("tok".into());
    restricted_entry.resolved_url = "https://host/previews/tok/".into();
    restricted
        .preview
        .owners
        .request("direct-session", MAIN_WINDOW_ID, "direct", None);
    restricted
        .preview
        .shown
        .insert(("direct".into(), "direct-session".into()));
    restricted
        .preview
        .sessions
        .insert("direct-session".into(), restricted_entry);
    let mut rt_restricted = Runtime::new(
        restricted,
        |s, cx| layout::render(cx, |_| with_locale("en", || view::view(s))),
        (260.0, 500.0),
        Env::new(true, 1.0),
    );
    rt_restricted.update(|s, _| sync(s));
    rt_restricted.frame(0.0);
    assert!(rt_restricted.state.preview.unavailable_key().is_some());
    assert!(
        rt_restricted
            .find("web-preview-open-external-fallback")
            .is_none(),
        "restricted session preview must not expose an external-browser fallback"
    );
}

#[test]
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
fn desktop_preview_toolbar_exposes_viewport_and_a_toggleable_comment_mode() {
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
    rt.frame(0.0);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("Viewport size"), "{tree}");
    assert!(tree.contains("Comment mode"), "{tree}");
    let (x, y) = rt.find(comment::BUTTON).unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.01);
    assert!(comment::enabled(&rt.state));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert!(!comment::enabled(&rt.state));
}

#[test]
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
fn viewport_picker_applies_a_landscape_preset_and_retains_its_localized_value() {
    let mut s = test_state();
    s.preview
        .shown
        .insert(("direct".into(), "direct-session".into()));
    s.preview.sessions.insert(
        "direct-session".into(),
        SessionPreview::new(DEFAULT_PREVIEW_URL.into(), true),
    );
    let mut rt = Runtime::new(
        s,
        |s, cx| {
            layout::render(cx, |_| {
                with_locale("fr", || {
                    let mut layers = Vec::new();
                    viewport_picker::overlays(s, &mut layers);
                    layout::with_overlays(view::view_with_toolbar(s, true), layers)
                })
            })
        },
        (390.0, 620.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let (x, y) = rt.find("web-preview-viewport-picker-trigger").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.01);
    assert!(viewport_picker_open(&rt.state));
    let label = with_locale("fr", || {
        crate::strings::t("browserFrame.viewport.mobileLandscape")
    });
    let option = rt
        .elements()
        .into_iter()
        .find(|el| el.role == "option" && el.label.as_deref() == Some(label))
        .unwrap();
    let [x, y, w, h] = option.rect;
    rt.pointer_down(x + w / 2.0, y + h / 2.0);
    rt.pointer_up(x + w / 2.0, y + h / 2.0);
    rt.frame(0.02);
    assert!(!viewport_picker_open(&rt.state));
    assert_eq!(
        rt.state.preview.sessions["direct-session"].viewport,
        viewport_picker::Preset::MobileLandscape
    );
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains(&format!(r#""value":"{label}""#)), "{tree}");
}

#[test]
fn narrow_preview_leaves_space_to_edit_the_address() {
    let mut s = test_state();
    s.preview.sessions.insert(
        "direct-session".into(),
        SessionPreview::new(DEFAULT_PREVIEW_URL.into(), false),
    );
    let mut rt = Runtime::new(
        s,
        |s, cx| {
            layout::render(cx, |_| {
                with_locale("en", || {
                    let compact = rune_theme_codenomad::web_preview::compact_toolbar(320.0);
                    view::view_with_toolbar(s, compact)
                })
            })
        },
        (320.0, 420.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let address = rt
        .elements()
        .into_iter()
        .find(|el| el.label.as_deref() == Some("Preview URL") && el.focusable)
        .expect("address remains editable");
    assert!(address.rect[2] > 100.0);
}

#[test]
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
fn another_sessions_native_failure_does_not_hide_the_current_address() {
    let mut s = test_state();
    s.preview.platform.ensure(
        None,
        (ViewKind::WebPreview, "previous-session".into()),
        DEFAULT_PREVIEW_URL,
        false,
        None,
        Default::default(),
        s.wake.clone(),
    );
    s.preview.sessions.insert(
        "direct-session".into(),
        SessionPreview::new(DEFAULT_PREVIEW_URL.into(), true),
    );
    s.preview
        .shown
        .insert(("direct".into(), "direct-session".into()));
    sync(&mut s);

    let mut rt = Runtime::new(
        s,
        |s, cx| layout::render(cx, |_| with_locale("en", || view::view(s))),
        (960.0, 640.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(rt.find("web-preview-address").is_some());
    assert!(rt.find("web-preview-refresh").is_some());
}

#[test]
fn native_preview_hides_immediately_when_modal_or_overlay_opens() {
    let mut s = test_state();
    s.preview
        .owners
        .request("direct-session", MAIN_WINDOW_ID, "direct", None);
    s.preview
        .shown
        .insert(("direct".into(), "direct-session".into()));
    s.preview.sessions.insert(
        "direct-session".into(),
        SessionPreview::new("http://localhost:3000/".into(), false),
    );
    s.preview.viewport_bounds = Some([20.0, 60.0, 800.0, 500.0]);

    sync(&mut s);
    assert!(
        s.preview.last_visible_for_test,
        "unoccluded active preview with valid bounds must be visible"
    );

    // Opening mobile header overflow menu must immediately hide the child webview.
    s.shell.header_menu_open = true;
    assert!(is_occluded(&s));
    sync(&mut s);
    assert!(
        !s.preview.last_visible_for_test,
        "occluded preview under header menu must hide native child view"
    );

    // Closing the menu restores visibility.
    s.shell.header_menu_open = false;
    assert!(!is_occluded(&s));
    sync(&mut s);
    assert!(s.preview.last_visible_for_test);

    let mut rt = Runtime::new(
        s,
        |s, cx| {
            layout::render(cx, |_| {
                let (trigger, menu) = crate::composer::menu::view(s);
                layout::with_overlays(rune::row().child(trigger), menu.into_iter().collect())
            })
        },
        (960.0, 640.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let (x, y) = rt.find("composer-more:trigger").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.01);
    rt.update(|s, _| sync(s));
    assert!(rt.find("composer-more:item:attach").is_some());
    assert!(!rt.state.preview.last_visible_for_test);
    rt.key(rune::KeyEvent {
        key: rune::Key::Escape,
        mods: Default::default(),
    });
    rt.frame(0.02);
    rt.update(|s, _| sync(s));
    assert!(rt.state.preview.last_visible_for_test);

    rt.update(|s, tx| {
        crate::timeline::search::fixture_scope_open(
            s,
            Some(Backend::unauthenticated("http://127.0.0.1:9898/").unwrap()),
            false,
        );
        crate::timeline::search::open(s, tx);
        crate::timeline::poll(s, tx);
        sync(s);
    });
    assert!(crate::timeline::search::is_open(&rt.state));
    assert!(is_showing_for_active_session(&rt.state));
    assert!(rt.state.preview.owners.get("direct-session").is_some());
    assert!(!rt.state.preview.last_visible_for_test);
    rt.update(|s, _| {
        crate::timeline::search::close(s);
        sync(s);
    });
    assert!(rt.state.preview.last_visible_for_test);
}
