use super::*;
use crate::strings::with_locale;
use codenomad_client::sidecars::{PrefixMode, SideCarStatus};
use rune::{Env, Runtime};
use rune_theme_codenomad::layout;

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
mod lifecycle;

fn test_state() -> State {
    let mut s = crate::init();
    s.screen = crate::Screen::Chat { launcher: None };
    s
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn pinned_preview_requires_a_proxy_before_display() {
    let mut s = test_state();
    let pin = "ab".repeat(32).try_into().unwrap();
    let backend =
        Backend::connect_with_pinned_device_cookie("https://127.0.0.1:9", "fixture", Some(&pin))
            .unwrap();
    crate::settings::connected(&mut s, &backend);
    let session = "direct-session";
    s.preview.sessions.insert(
        session.into(),
        SessionPreview::new("https://example.test/".into(), false),
    );
    let mut rt = Runtime::new(
        s,
        |s, cx| layout::render(cx, |_| with_locale("en", || view::view(s))),
        (960.0, 640.0),
        Env::new(true, 1.0),
    );
    rt.update(toggle_active_session);
    rt.frame(0.0);
    let entry = &rt.state.preview.sessions[session];
    assert!(entry.resolved_url.is_empty());
    assert!(entry.proxy_token.is_none());
    assert!(entry.restricted);
    assert!(rt.state.preview.platform.active_key().is_none());
}
#[test]
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
fn catalogue_delete_cleans_only_the_owning_tabs_parked_preview() {
    let mut s = test_state();
    let source = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let session = "ses_background";
    s.preview
        .owners
        .request(session, MAIN_WINDOW_ID, "owner", None);
    s.preview.sessions.insert(
        session.into(),
        SessionPreview::new(DEFAULT_PREVIEW_URL.into(), false),
    );
    s.preview.parked.ensure_slot(session);
    on_catalogue_session_deleted(&mut s, session, "other-tab", &source);
    assert!(s.preview.parked.contains_key(session));
    on_catalogue_session_deleted(&mut s, session, "owner", &source);
    assert!(!s.preview.parked.contains_key(session));
    assert!(!s.preview.sessions.contains_key(session));
    assert!(s.preview.owners.get(session).is_none());
}

#[test]
fn single_owner_conflict_and_revision_transfer_render_and_switch() {
    let mut s = test_state();
    // Tab A claims session "ses-1"
    let (owner_a, _) = s
        .preview
        .owners
        .request("ses-1", MAIN_WINDOW_ID, "tab-a", None);
    assert_eq!(owner_a.instance_id, "tab-a");
    s.preview.sessions.insert(
        "ses-1".into(),
        SessionPreview::new("http://localhost:3000/".into(), false),
    );

    // Direct tab ("direct") tries to show same session "ses-1" -> conflict!
    s.preview
        .shown
        .insert(("direct".into(), "direct-session".into()));
    let (owner_other, _) =
        s.preview
            .owners
            .request("direct-session", MAIN_WINDOW_ID, "other-tab", None);
    s.preview.sessions.insert(
        "direct-session".into(),
        SessionPreview::new("http://localhost:3000/".into(), false),
    );

    let mut rt = Runtime::new(
        s,
        |s, cx| layout::render(cx, |_| with_locale("en", || view::view(s))),
        (960.0, 640.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.frame(0.01);
    let tree = rt.accessibility_json().to_string();
    assert!(
        tree.contains("Preview open in another tab"),
        "conflict status must render: {tree}"
    );
    assert!(rt.find("web-preview-owner-go").is_some());
    assert!(rt.find("web-preview-owner-transfer").is_some());
    assert!(rt.state.preview.viewport_bounds.is_some());

    // Clicking "Open here" transfers ownership to "direct" with exact revision.
    let transfer = rt.find("web-preview-owner-transfer").unwrap();
    rt.pointer_down(transfer.0, transfer.1);
    rt.pointer_up(transfer.0, transfer.1);
    rt.frame(0.02);

    let new_owner = rt.state.preview.owners.get("direct-session").unwrap();
    assert_eq!(new_owner.instance_id, "direct");
    assert!(new_owner.revision > owner_other.revision);
    assert!(rt.find("web-preview-owner-transfer").is_none());
    assert!(rt.find("web-preview-viewport").is_some());
    assert!(rt.state.preview.viewport_bounds.is_some());
}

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
fn known_native_history_prevents_a_false_back_after_returning_to_the_first_page() {
    let mut entry = SessionPreview::new("https://site.test/a".into(), true);
    entry.record_location("https://site.test/b".into());
    entry.native_history_known = true;
    entry.native_can_back = true;
    assert!(entry.can_back(true));
    entry.record_location("https://site.test/a".into());
    entry.native_can_back = false;
    entry.native_can_forward = true;
    assert!(!entry.can_back(true));
    assert!(entry.can_forward(true));
}

#[test]
fn reopening_a_native_preview_recovers_the_previous_saved_address() {
    let mut entry = SessionPreview::new("https://site.test/a".into(), true);
    entry.record_location("https://site.test/b".into());
    entry.native_restore = Some(entry.history.clone());
    entry.native_history_known = true;
    assert!(entry.can_back(true));
    entry.record_location("https://site.test/c".into());
    entry.history.back();
    entry.record_location("https://site.test/b".into());
    assert_eq!(
        entry.restore_native_step(false).as_deref(),
        Some("https://site.test/a"),
    );
    assert_eq!(entry.history.forward(), Some("https://site.test/b"));
    assert_eq!(entry.history.forward(), Some("https://site.test/c"));
}

#[test]
fn navigation_branches_discard_the_restored_forward_entry() {
    let mut entry = SessionPreview::new("https://site.test/a".into(), false);
    entry.record_location("https://site.test/b".into());
    entry.history.back();
    entry.native_restore = Some(entry.history.clone());
    entry.native_history_known = true;
    assert!(entry.can_forward(true));
    entry.record_location("https://site.test/c".into());
    assert!(!entry.can_forward(true));
    assert!(entry.restore_native_step(true).is_none());
}

#[test]
fn a_back_requested_by_the_native_page_is_restored_as_a_forward_entry() {
    let mut entry = SessionPreview::new("https://site.test/a".into(), false);
    entry.native_can_back = true;
    entry.record_native_location("https://site.test/b".into(), false);
    entry.native_can_back = false;
    entry.native_can_forward = true;
    entry.record_native_location("https://site.test/a".into(), false);
    entry.native_restore = Some(entry.history.clone());
    entry.native_can_forward = false;
    entry.native_history_known = true;
    assert!(!entry.can_back(true));
    assert_eq!(
        entry.restore_native_step(true).as_deref(),
        Some("https://site.test/b")
    );
}

#[test]
fn replacing_the_first_native_page_updates_the_address_restored_on_reopen() {
    let mut entry = SessionPreview::new("https://site.test/a".into(), false);
    entry.native_history_known = true;
    entry.record_native_location("https://site.test/b".into(), false);
    entry.native_restore = Some(entry.history.clone());
    assert_eq!(entry.target_url, "https://site.test/b");
    assert!(!entry.can_back(true));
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

#[test]
fn sidecar_preview_renders_locked_base_and_clamps_traversal_paths() {
    let sidecar = SideCar {
        id: "docs".into(),
        name: "Docs".into(),
        port: 4000,
        insecure: true,
        prefix_mode: PrefixMode::Preserve,
        status: SideCarStatus::Running,
        created_at: "t".into(),
        updated_at: "t".into(),
    };
    let backend = Backend::unauthenticated("http://127.0.0.1:9898/").unwrap();
    let preview = SideCarPreview::new(sidecar, backend);
    assert_eq!(preview.locked_base_label(), "Docs:4000/sidecars/docs");
    assert_eq!(
        preview.resolve_relative_path("guide/intro"),
        "http://127.0.0.1:9898/sidecars/docs/guide/intro"
    );
    // Path traversal, encoded dots, and backslashes stay clamped under `/sidecars/docs/`.
    assert_eq!(
        preview.resolve_relative_path("../../api/sidecars?a=1#frag"),
        "http://127.0.0.1:9898/sidecars/docs/api/sidecars?a=1#frag"
    );
    assert_eq!(
        preview.resolve_relative_path("%2e%2e/%2e%2e/secret"),
        "http://127.0.0.1:9898/sidecars/docs/secret"
    );
    assert_eq!(
        preview.resolve_relative_path(r"\..\nested\page"),
        "http://127.0.0.1:9898/sidecars/docs/nested/page"
    );
    assert_eq!(
        preview.display_path_from_url("http://127.0.0.1:9898/sidecars/docs/guide/intro"),
        "/guide/intro"
    );
    // Sibling SideCar ID prefix collision (`docs` vs `docs2`) never leaks tail.
    assert_eq!(
        preview.display_path_from_url("http://127.0.0.1:9898/sidecars/docs2/guide"),
        "/"
    );

    let mut s = test_state();
    s.preview.active_sidecar = Some(preview);
    let mut rt = Runtime::new(
        s,
        |s, cx| layout::render(cx, |_| with_locale("en", || view::view(s))),
        (960.0, 640.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("Docs:4000/sidecars/docs"), "{tree}");
    assert!(rt.find("web-preview-close").is_some());
    assert!(rt.find("web-preview-external").is_some());
}

#[test]
fn restricted_preview_never_navigates_without_proxy_token_and_close_releases_owner() {
    let mut s = test_state();
    let mut restricted = SessionPreview::new("http://localhost:3000/".into(), true);
    assert!(!restricted.can_navigate_resolved());
    assert!(restricted.resolved_url.is_empty());
    restricted.error = Some("Connection failed".into());
    s.preview
        .sessions
        .insert("direct-session".into(), restricted);
    s.preview
        .owners
        .request("direct-session", MAIN_WINDOW_ID, "direct", None);
    s.preview
        .shown
        .insert(("direct".into(), "direct-session".into()));
    s.preview.viewport_bounds = Some([0.0, 0.0, 800.0, 600.0]);

    // Restricted entry without proxy_token stays hidden even when unoccluded with bounds.
    sync(&mut s);
    assert!(!s.preview.last_visible_for_test);

    // Closing the active preview releases session ownership so another tab can open cleanly.
    let mut rt = Runtime::new(
        s,
        |s, cx| layout::render(cx, |_| with_locale("en", || view::view(s))),
        (960.0, 640.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.update(|s, tx| close_active(s, tx));
    assert!(rt.state.preview.owners.get("direct-session").is_none());
}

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
fn closing_tab_evicts_released_unowned_sessions_from_preview_cache() {
    let mut s = test_state();
    s.preview.sessions.insert(
        "ses-evict".into(),
        SessionPreview::new("http://localhost:3000/".into(), false),
    );
    s.preview
        .owners
        .request("ses-evict", MAIN_WINDOW_ID, "tab-a", None);
    s.preview.shown.insert(("tab-a".into(), "ses-evict".into()));

    on_tab_closed(&mut s, "tab-a");
    assert!(
        !s.preview.sessions.contains_key("ses-evict"),
        "released unowned preview session must be evicted when its tab closes"
    );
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
#[cfg(any(
    target_os = "android",
    target_os = "windows",
    target_os = "macos",
    target_os = "linux"
))]
fn restricted_native_navigation_records_only_the_logical_site_address() {
    let mut s = test_state();
    let mut entry = SessionPreview::new("https://app.test/a".into(), true);
    entry.proxy_token = Some("fixture".into());
    entry.resolved_url = "https://host.test/previews/fixture/a".into();
    s.preview.sessions.insert("session".into(), entry);
    let mut rt = Runtime::new(s, |_, _| rune::el(), (400.0, 300.0), Env::new(true, 1.0));
    let content = "https://host.test/previews/fixture/b?q=1#item";
    let logical = "https://app.test/b?q=1#item";
    for source in [
        content,
        "https://other.test/previews/fixture/c",
        "https://host.test/previews/fixture-other/c",
    ] {
        rt.update(|s, tx| {
            apply_session_events(
                s,
                "session",
                vec![
                    WebViewEvent::SourceChanged(source.into()),
                    WebViewEvent::HistoryChanged {
                        can_go_back: true,
                        can_go_forward: false,
                    },
                ],
                tx,
            );
        });
        let entry = &rt.state.preview.sessions["session"];
        assert_eq!(entry.resolved_url, content);
        assert_eq!(entry.address.text, logical);
        assert_eq!(entry.target_url, logical);
        assert_eq!(entry.history.current(), Some(logical));
    }
    let entry = rt.state.preview.sessions.get_mut("session").unwrap();
    assert_eq!(entry.history.back(), Some("https://app.test/a"));
}

#[test]
fn direct_navigation_events_preserve_active_webview_and_proxy_loading() {
    let mut s = test_state();
    let session = "direct-session";
    s.preview.sessions.insert(
        session.into(),
        SessionPreview::new("https://example.test/start".into(), false),
    );
    let sidecar = SideCar {
        id: "docs".into(),
        name: "Docs".into(),
        port: 4000,
        insecure: true,
        prefix_mode: PrefixMode::Preserve,
        status: SideCarStatus::Running,
        created_at: "t".into(),
        updated_at: "t".into(),
    };
    let backend = Backend::unauthenticated("http://127.0.0.1:9898/").unwrap();
    let sidecar_preview = SideCarPreview::new(sidecar, backend);
    let sidecar_key = sidecar_preview.platform_key();
    s.preview.active_sidecar = Some(sidecar_preview);

    let mut rt = Runtime::new(s, |_, _| rune::el(), (400.0, 300.0), Env::new(true, 1.0));
    rt.update(|s, tx| {
        with_locale("en", || {
            // Direct WebView navigation events must not overload `entry.loading` (owned by proxy
            // flights) or mask the active WebView behind a persistent error banner.
            apply_session_events(
                s,
                session,
                vec![
                    WebViewEvent::NavigationStarting("https://example.test/404".into()),
                    WebViewEvent::NavigationCompleted {
                        success: false,
                        can_go_back: true,
                        can_go_forward: false,
                    },
                    WebViewEvent::NavigationBlocked,
                ],
                tx,
            );
            let entry = &s.preview.sessions[session];
            assert!(!entry.loading);
            assert!(entry.error.is_none());
            assert!(entry.native_can_back);
            assert!(entry.native_history_known);

            apply_sidecar_events(
                s,
                &sidecar_key,
                vec![
                    WebViewEvent::NavigationStarting(
                        "http://127.0.0.1:9898/sidecars/docs/missing".into(),
                    ),
                    WebViewEvent::NavigationCompleted {
                        success: false,
                        can_go_back: true,
                        can_go_forward: false,
                    },
                    WebViewEvent::NavigationBlocked,
                ],
                tx,
            );
            assert!(
                s.preview
                    .active_sidecar
                    .as_ref()
                    .is_some_and(|sc| sc.error.is_none() && sc.native_can_back)
            );
        });
    });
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
