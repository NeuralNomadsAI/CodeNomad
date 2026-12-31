use super::*;

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn pinned_preview_requires_a_proxy_before_display() {
    let mut s = test_state();
    let pin = "ab".repeat(32).try_into().unwrap();
    let backend =
        Backend::connect_with_pinned_device_cookie("https://127.0.0.1:9", "fixture", Some(&pin))
            .unwrap();
    crate::settings::connected(&mut s, &backend);
    let page = direct();
    let mut entry = SessionPreview::new("https://example.test/".into(), false);
    entry.source = Some((&backend).into());
    s.preview.sessions.insert(page.clone(), entry);
    let mut rt = Runtime::new(
        s,
        |s, cx| layout::render(cx, |_| with_locale("en", || view::view(s))),
        (960.0, 640.0),
        Env::new(true, 1.0),
    );
    rt.update(toggle_active_session);
    rt.frame(0.0);
    let entry = &rt.state.preview.sessions[&page];
    assert!(entry.resolved_url.is_empty());
    assert!(entry.proxy_token.is_none());
    assert!(entry.restricted);
    assert!(rt.state.preview.platform.active_key().is_none());
}

#[test]
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
fn catalogue_delete_without_a_recorded_server_cleans_the_reporting_tabs_parked_preview() {
    let mut s = test_state();
    let source = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let session = "ses_background";
    let page = PreviewKey::new("owner", session);
    s.preview.sessions.insert(
        page.clone(),
        SessionPreview::new(DEFAULT_PREVIEW_URL.into(), false),
    );
    s.preview.parked.ensure_slot(&page);
    on_catalogue_session_deleted(&mut s, session, "other-tab", &source);
    assert!(s.preview.parked.contains_key(&page));
    on_catalogue_session_deleted(&mut s, session, "owner", &source);
    assert!(!s.preview.parked.contains_key(&page));
    assert!(!s.preview.sessions.contains_key(&page));
}

#[test]
fn deleting_a_conversation_closes_its_page_in_every_tab_of_the_server() {
    let mut s = test_state();
    let source = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    for tab in ["a", "b"] {
        let mut entry = SessionPreview::new(DEFAULT_PREVIEW_URL.into(), false);
        entry.source = Some((&source).into());
        entry.open = true;
        s.preview
            .sessions
            .insert(PreviewKey::new(tab, "ses"), entry);
    }
    on_catalogue_session_deleted(&mut s, "ses", "a", &source);
    assert!(s.preview.sessions.is_empty());
}

#[test]
fn two_tabs_of_a_conversation_keep_their_own_address() {
    let mut rt = Runtime::new(
        test_state(),
        |_, _| rune::el(),
        (960.0, 640.0),
        Env::new(true, 1.0),
    );
    let (a, b) = (PreviewKey::new("a", "ses"), PreviewKey::new("b", "ses"));
    rt.update(|s, tx| {
        open_session_preview(s, "ses", "a", Some("https://example.test/one"), tx);
        // The second tab starts at the conversation's last address.
        open_session_preview(s, "ses", "b", None, tx);
        assert_eq!(
            s.preview.sessions[&b].target_url,
            "https://example.test/one"
        );
        open_session_preview(s, "ses", "b", Some("https://example.test/two"), tx);
        open_session_preview(s, "ses", "a", None, tx);
    });
    let sessions = &rt.state.preview.sessions;
    assert_eq!(sessions[&a].target_url, "https://example.test/one");
    assert_eq!(sessions[&b].target_url, "https://example.test/two");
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
    let preview = SideCarPreview::new(sidecar, backend, false);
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
fn restricted_preview_never_navigates_without_proxy_token_and_close_closes_the_page() {
    let mut s = test_state();
    let mut restricted = SessionPreview::new("http://localhost:3000/".into(), true);
    assert!(!restricted.can_navigate_resolved());
    assert!(restricted.resolved_url.is_empty());
    restricted.error = Some("Connection failed".into());
    restricted.open = true;
    s.preview.sessions.insert(direct(), restricted);
    s.preview.shown.insert(direct());
    s.preview.viewport_bounds = Some([0.0, 0.0, 800.0, 600.0]);

    // Restricted entry without proxy_token stays hidden even when unoccluded with bounds.
    sync(&mut s);
    assert!(!s.preview.last_visible_for_test);

    let mut rt = Runtime::new(
        s,
        |s, cx| layout::render(cx, |_| with_locale("en", || view::view(s))),
        (960.0, 640.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.update(|s, tx| close_active(s, tx));
    assert!(!rt.state.preview.sessions[&direct()].open);
}
