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
fn the_next_load_recovers_from_a_failure_the_view_reported() {
    use super::super::host_common::EmbeddedHostOwner;
    use codenomad_desktop_webview::WebViewError;

    fn fail(host: &mut PlatformHost) {
        let failed = WebViewEvent::InitFailed(WebViewError::NavigationFailed);
        host.embedded_mut().observe(&failed);
        assert!(host.unavailable_key().is_some());
    }
    let mut host = PlatformHost::default();
    fail(&mut host);
    host.reload();
    assert!(host.unavailable_key().is_none());
    fail(&mut host);
    host.navigate(DEFAULT_PREVIEW_URL).unwrap();
    assert!(host.unavailable_key().is_none());
    fail(&mut host);
    host.embedded_mut()
        .observe(&WebViewEvent::NavigationStarting(String::new()));
    assert!(host.unavailable_key().is_none());

    // A view that could not be created is tried again after a reload.
    let wake = test_state().wake.clone();
    let ensure = |host: &mut PlatformHost| {
        host.ensure(
            None,
            (ViewKind::WebPreview, direct()),
            DEFAULT_PREVIEW_URL,
            false,
            None,
            Default::default(),
            wake.clone(),
        );
    };
    ensure(&mut host);
    host.reload();
    assert!(host.unavailable_key().is_none());
    ensure(&mut host);
    assert!(host.unavailable_key().is_some());

    // A SideCar's own error goes with the reload too.
    let sidecar = SideCar {
        id: "docs".into(),
        name: "Docs".into(),
        port: 4000,
        insecure: true,
        prefix_mode: PrefixMode::Strip,
        status: SideCarStatus::Running,
        created_at: "t".into(),
        updated_at: "t".into(),
    };
    let backend = Backend::unauthenticated("http://127.0.0.1:9898/").unwrap();
    let mut sidecar = SideCarPreview::new(sidecar, backend, false);
    sidecar.error = Some("failed".into());
    let mut s = test_state();
    s.preview.active_sidecar = Some(sidecar);
    sync(&mut s);
    let mut rt = Runtime::new(s, |_, _| rune::el(), (400.0, 300.0), Env::new(true, 1.0));
    rt.update(reload);
    assert!(
        rt.state
            .preview
            .active_sidecar
            .as_ref()
            .is_some_and(|sidecar| sidecar.error.is_none())
    );
}

#[test]
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
fn unavailable_session_preview_offers_external_open_only_for_direct_urls() {
    let mut rt = Runtime::new(
        test_state(),
        |s, cx| layout::render(cx, |_| with_locale("fr", || view::view(s))),
        (260.0, 500.0),
        Env::new(true, 1.0),
    );
    rt.update(toggle_active_session);
    rt.frame(0.0);
    assert!(rt.state.preview.unavailable_key().is_some());
    rt.click("web-preview-open-external-fallback");
    assert_eq!(rt.take_url_requests(), [DEFAULT_PREVIEW_URL]);

    // Restricted (proxied) session previews must keep their content URL confined.
    let mut restricted = test_state();
    let mut restricted_entry = SessionPreview::new(DEFAULT_PREVIEW_URL.into(), true);
    restricted_entry.proxy_token = Some("tok".into());
    restricted_entry.resolved_url = "https://host/previews/tok/".into();
    restricted.preview.shown.insert(direct());
    restricted
        .preview
        .sessions
        .insert(direct(), restricted_entry);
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
    rt_restricted.update(open_external);
    assert!(
        rt_restricted.take_url_requests().is_empty(),
        "restricted session preview must not open its content URL externally"
    );
}

#[test]
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
fn desktop_preview_toolbar_exposes_viewport_and_a_toggleable_comment_mode() {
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
fn narrow_preview_address_remains_editable() {
    let mut s = test_state();
    s.preview.sessions.insert(
        direct(),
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
    assert!(
        rt.elements()
            .into_iter()
            .any(|el| el.label.as_deref() == Some("Preview URL") && el.focusable),
        "address remains focusable"
    );
    rt.click("web-preview-address");
    rt.key(rune::KeyEvent {
        key: rune::Key::Text("x".into()),
        mods: Default::default(),
    });
    rt.frame(0.02);
    assert!(
        rt.state.preview.sessions[&direct()]
            .address
            .text
            .contains('x')
    );
}

#[test]
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
fn another_sessions_native_failure_does_not_hide_the_current_address() {
    let mut s = test_state();
    s.preview.platform.ensure(
        None,
        (
            ViewKind::WebPreview,
            PreviewKey::new("direct", "previous-session"),
        ),
        DEFAULT_PREVIEW_URL,
        false,
        None,
        Default::default(),
        s.wake.clone(),
    );
    s.preview.sessions.insert(
        direct(),
        SessionPreview::new(DEFAULT_PREVIEW_URL.into(), true),
    );
    s.preview.shown.insert(direct());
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
    s.preview.shown.insert(direct());
    s.preview.sessions.insert(
        direct(),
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
    assert!(!rt.state.preview.last_visible_for_test);
    rt.update(|s, _| {
        crate::timeline::search::close(s);
        sync(s);
    });
    assert!(rt.state.preview.last_visible_for_test);
}
