use super::*;

#[test]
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
                with_locale("fr", || view::view_with_toolbar(s, true))
            })
        },
        (390.0, 620.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let closed_viewport = rt.presented("web-preview-viewport").unwrap().0;
    let (x, y) = rt.find("web-preview-viewport-picker-trigger").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.01);
    assert!(viewport_picker_open(&rt.state));
    let open_viewport = rt.presented("web-preview-viewport").unwrap().0;
    assert!(
        open_viewport[1] > closed_viewport[1] && open_viewport[3] > 100.0,
        "inline strip must shift the viewport down without hiding it: closed={closed_viewport:?} open={open_viewport:?}"
    );
    let label = with_locale("fr", || {
        crate::strings::t("browserFrame.viewport.mobileLandscape")
    });
    let option = rt
        .elements()
        .into_iter()
        .find(|el| el.role == "option" && el.label.as_deref() == Some(label))
        .unwrap();
    let [x, y, w, h] = option.rect;
    assert!(w >= 120.0, "option must show full preset label: {w}");
    rt.pointer_down(x + w / 2.0, y + h / 2.0);
    rt.pointer_up(x + w / 2.0, y + h / 2.0);
    rt.frame(0.02);
    assert!(!viewport_picker_open(&rt.state));
    assert_eq!(
        rt.state.preview.sessions["direct-session"].viewport,
        super::super::viewport_picker::Preset::MobileLandscape
    );
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains(&format!(r#""value":"{label}""#)), "{tree}");
}

#[test]
fn native_preview_stays_visible_while_inline_viewport_strip_is_open() {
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
    assert!(s.preview.last_visible_for_test);

    fixture_open_viewport_picker(&mut s);
    s.preview.viewport_bounds = Some([20.0, 96.0, 800.0, 464.0]);
    sync(&mut s);
    assert!(viewport_picker_open(&s));
    assert!(
        s.preview.last_visible_for_test,
        "native child preview must stay visible while the inline viewport strip is open"
    );
}

#[test]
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
    let closed_viewport = floating.presented("web-preview-viewport").unwrap().0;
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
    let open_viewport = floating.presented("web-preview-viewport").unwrap().0;
    assert!(
        open_viewport[1] > closed_viewport[1] && open_viewport[3] > 100.0,
        "detached inline strip must shift viewport down: closed={closed_viewport:?} open={open_viewport:?}"
    );
    let label = with_locale("en", || crate::strings::t("browserFrame.viewport.mobile"));
    let option = floating
        .elements()
        .into_iter()
        .find(|el| el.role == "option" && el.label.as_deref() == Some(label))
        .expect("mobile viewport option");
    let [ox, oy, ow, oh] = option.rect;
    assert!(ow >= 120.0, "detached option must show full label: {ow}");
    floating.pointer_down(ox + ow / 2.0, oy + oh / 2.0);
    floating.pointer_up(ox + ow / 2.0, oy + oh / 2.0);
    floating.frame(0.03);
    assert_eq!(
        floating.state.preview.sessions["direct-session"].viewport,
        super::super::viewport_picker::Preset::Mobile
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

#[test]
fn detaching_or_toggling_comment_closes_open_inline_viewport_strip() {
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
    rt.update(|s, _| {
        s.preview.viewport_bounds = Some([20.0, 60.0, 800.0, 500.0]);
        fixture_open_viewport_picker(s);
    });
    assert!(viewport_picker_open(&rt.state));

    // Enabling comment mode closes the inline strip so clicks in the WebView are not dropped.
    rt.update(comment::toggle);
    assert!(comment::enabled(&rt.state));
    assert!(
        !viewport_picker_open(&rt.state),
        "enabling comment mode must dismiss the open inline viewport strip"
    );

    // Reopen strip and detach: main window must clear viewport_picker_scope so shortcuts stay active.
    rt.update(|s, _| fixture_open_viewport_picker(s));
    assert!(viewport_picker_open(&rt.state));
    rt.update(detached::detach_active);
    assert!(
        !viewport_picker_open(&rt.state),
        "detaching the preview must clear viewport_picker_scope in the main window"
    );

    // Syncing while not showing the preview also clears any stale viewport_picker_scope.
    rt.update(|s, _| {
        fixture_open_viewport_picker(s);
        sync(s);
    });
    assert!(
        !viewport_picker_open(&rt.state),
        "sync must clear viewport_picker_scope when no docked session preview is showing"
    );
}
