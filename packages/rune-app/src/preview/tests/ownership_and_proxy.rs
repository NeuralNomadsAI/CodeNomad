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
    let session = "direct-session";
    let mut entry = SessionPreview::new("https://example.test/".into(), false);
    entry.source = Some((&backend).into());
    s.preview.sessions.insert(session.into(), entry);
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
