use super::*;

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
#[cfg(any(
    target_os = "android",
    target_os = "ios",
    target_os = "windows",
    target_os = "macos",
    target_os = "linux"
))]
fn restricted_native_navigation_records_only_the_logical_site_address() {
    let mut s = test_state();
    let mut entry = SessionPreview::new("https://app.test/a".into(), true);
    entry.proxy_token = Some("fixture".into());
    entry.resolved_url = "https://host.test/previews/fixture/a".into();
    entry.proxy_site = bridge::Site::new(&entry.resolved_url, &entry.target_url, "fixture");
    let page = direct();
    s.preview.sessions.insert(page.clone(), entry);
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
                &page,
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
        let entry = &rt.state.preview.sessions[&page];
        assert_eq!(entry.resolved_url, content);
        assert_eq!(entry.address.text, logical);
        assert_eq!(entry.target_url, logical);
        assert_eq!(entry.history.current(), Some(logical));
    }
    let entry = rt.state.preview.sessions.get_mut(&page).unwrap();
    assert_eq!(entry.history.back(), Some("https://app.test/a"));
}

#[test]
#[cfg(any(
    target_os = "android",
    target_os = "ios",
    target_os = "windows",
    target_os = "macos",
    target_os = "linux"
))]
fn following_a_public_link_and_going_back_keeps_the_original_remote_site() {
    let mut s = test_state();
    let page = direct();
    let start = "http://localhost:4100/shop";
    let content = "http://cap.preview.localhost:4000/previews/fixture/shop";
    let public = "https://example.org/news?q=one#two";
    let mut entry = SessionPreview::new(start.into(), true);
    entry.proxy_token = Some("fixture".into());
    entry.resolved_url = content.into();
    entry.proxy_site = bridge::Site::new(content, start, "fixture");
    entry.proxy_site.as_mut().unwrap().set_direct(public);
    entry.native_history_known = true;
    s.preview.sessions.insert(page.clone(), entry);
    let mut rt = Runtime::new(s, |_, _| rune::el(), (400.0, 300.0), Env::new(true, 1.0));
    for (url, expected, back) in [
        (public, public, true),
        (content, start, false),
        (public, public, true),
    ] {
        rt.update(|s, tx| {
            apply_session_events(
                s,
                &page,
                vec![
                    WebViewEvent::SourceChanged(url.into()),
                    WebViewEvent::HistoryChanged {
                        can_go_back: back,
                        can_go_forward: !back,
                    },
                ],
                tx,
            );
        });
        let entry = &rt.state.preview.sessions[&page];
        assert_eq!(entry.address.text, expected);
        assert_eq!(entry.resolved_url, url);
        assert_eq!(entry.history.current(), Some(expected));
        assert_eq!(entry.history.urls(), [start, public]);
    }
}

#[test]
fn direct_navigation_events_preserve_active_webview_and_proxy_loading() {
    let mut s = test_state();
    let page = direct();
    s.preview.sessions.insert(
        page.clone(),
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
    let sidecar_preview = SideCarPreview::new(sidecar, backend, false);
    let sidecar_key = sidecar_preview.platform_key();
    s.preview.active_sidecar = Some(sidecar_preview);

    let mut rt = Runtime::new(s, |_, _| rune::el(), (400.0, 300.0), Env::new(true, 1.0));
    rt.update(|s, tx| {
        with_locale("en", || {
            // Direct WebView navigation events must not overload `entry.loading` (owned by proxy
            // flights) or mask the active WebView behind a persistent error banner.
            apply_session_events(
                s,
                &page,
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
            let entry = &s.preview.sessions[&page];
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
