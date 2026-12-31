use super::*;
use codenomad_client::settings::servers::{RemoteServerProfile, admit_profile};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const SESSION: &str = "direct-session";
const START: &str = "http://localhost:3000/a";
const NEXT: &str = "http://localhost:3000/b?q=1#item";

fn runtime(s: State) -> Runtime<State> {
    Runtime::new(s, |_, _| rune::el(), (960.0, 640.0), Env::new(true, 1.0))
}

// Keep the isolated listener bound until the test finishes. No real saved server is involved.
fn relay() -> (Backend, TcpListener) {
    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let host = Backend::unauthenticated(&base).unwrap();
        let profile = RemoteServerProfile {
            id: "fixture".into(),
            name: "Fixture".into(),
            base_url: base,
            skip_tls_verify: false,
            tls_pin: None,
            ssh: None,
            extra: Default::default(),
        };
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0; 4096];
            let n = stream.read(&mut buf).await.unwrap();
            assert!(buf[..n].starts_with(b"GET /api/backends/fixture/api/meta "));
            let body = r#"{"serverId":"fixture","apiContract":1}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nX-CodeNomad-Backend-Authority: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                "a".repeat(43),
                body.len()
            );
            stream.write_all(response.as_bytes()).await.unwrap();
            listener
        });
        let backend = admit_profile(&host, &profile).await.unwrap();
        (backend, server.await.unwrap())
    })
}

fn navigate_remote(floating: bool, url: &str) -> (Runtime<State>, TcpListener) {
    let (backend, listener) = relay();
    let mut s = test_state();
    crate::settings::connected(&mut s, &backend);
    let mut entry = SessionPreview::new(START.into(), true);
    entry.source = Some((&backend).into());
    entry.proxy_backend = Some(backend);
    entry.proxy_token = Some("tok".into());
    entry.proxy_capability = Some("cap".into());
    entry.resolved_url = "http://cap.preview.localhost:4999/previews/tok/a".into();
    entry.proxy_site = bridge::Site::new(&entry.resolved_url, START, "tok");
    s.preview.sessions.insert(direct(), entry);
    let mut rt = runtime(s);
    rt.update(toggle_active_session);
    if floating {
        rt.update(detached::detach_active);
        assert!(detached::is_detached(&rt.state, &direct()));
    }
    assert!(rt.state.preview.sessions[&direct()].can_navigate_resolved());
    rt.update(|s, tx| open_session_preview(s, SESSION, "direct", Some(url), tx));
    (rt, listener)
}

fn assert_same_site(floating: bool) {
    let (rt, _listener) = navigate_remote(floating, NEXT);
    let entry = &rt.state.preview.sessions[&direct()];
    assert_eq!(entry.target_url, NEXT);
    assert_eq!(
        (
            entry.proxy_capability.as_deref(),
            entry.proxy_token.as_deref(),
            entry.loading
        ),
        (Some("cap"), Some("tok"), false),
        "same-site navigation must keep the original content address alive for Back"
    );
    assert_eq!(
        entry.resolved_url,
        "http://cap.preview.localhost:4999/previews/tok/b?q=1#item"
    );
}

#[test]
fn docked_same_site_keeps_capability() {
    assert_same_site(false);
}

#[test]
fn floating_same_site_keeps_capability() {
    assert_same_site(true);
}

#[test]
fn restored_history_reuses_the_site_and_preserves_forward() {
    let (mut rt, _listener) = navigate_remote(false, NEXT);
    rt.update(go_back);
    let entry = &rt.state.preview.sessions[&direct()];
    assert_eq!(entry.target_url, START);
    assert_eq!(
        entry.resolved_url,
        "http://cap.preview.localhost:4999/previews/tok/a"
    );
    assert!(entry.history.can_forward());
    rt.update(go_forward);
    let entry = &rt.state.preview.sessions[&direct()];
    assert_eq!(entry.target_url, NEXT);
    assert_eq!(entry.proxy_capability.as_deref(), Some("cap"));
    assert!(!entry.history.can_forward());
}

#[test]
fn changing_application_port_requires_new_capability() {
    for floating in [false, true] {
        let (rt, _listener) = navigate_remote(floating, "http://localhost:3001/b?q=1#item");
        let entry = &rt.state.preview.sessions[&direct()];
        assert!(entry.loading && !entry.can_navigate_resolved());
        assert!(entry.proxy_capability.is_none());
    }
}

#[test]
fn pending_selection_hides_previous_preview() {
    let mut s = test_state();
    s.screen = crate::Screen::Chat {
        launcher: Some(Box::new(crate::launcher::Launcher::fixture())),
    };
    s.preview.shown.insert(direct());
    s.preview
        .sessions
        .insert(direct(), SessionPreview::new(START.into(), false));
    s.preview.viewport_bounds = Some([20.0, 60.0, 800.0, 500.0]);
    sync(&mut s);
    assert!(s.preview.last_visible_for_test);
    crate::launcher::fixture_pending_selection(&mut s, "ses_b", "Target B");
    assert!(crate::launcher::pending_selection(&s).is_some());
    sync(&mut s);
    assert!(!s.preview.last_visible_for_test);
}

#[test]
fn a_closed_previews_address_and_history_outlive_its_tab() {
    let mut rt = runtime(test_state());
    rt.update(|s, tx| {
        open_session_preview(s, SESSION, "other", Some(START), tx);
        open_session_preview(s, SESSION, "other", Some(NEXT), tx);
        close_page(s, &PreviewKey::new("other", SESSION));
        on_tab_closed(s, "other");
        assert!(s.preview.sessions.is_empty());
    });
    rt.update(toggle_active_session);
    assert!(is_open_for_session(&rt.state, SESSION, "direct"));
    assert_eq!(rt.state.preview.sessions[&direct()].address.text, NEXT);
    rt.update(go_back);
    assert_eq!(rt.state.preview.sessions[&direct()].address.text, START);
}

#[test]
fn closing_a_tab_with_an_open_page_keeps_its_address_for_the_next() {
    let mut rt = runtime(test_state());
    rt.update(|s, tx| {
        open_session_preview(s, SESSION, "other", Some(NEXT), tx);
        on_tab_closed(s, "other");
        open_session_preview(s, SESSION, "direct", None, tx);
    });
    assert_eq!(rt.state.preview.sessions[&direct()].address.text, NEXT);
}

#[test]
fn a_second_tab_requests_its_own_address_for_a_remote_page() {
    let (mut rt, _listener) = navigate_remote(false, NEXT);
    rt.update(|s, tx| open_session_preview(s, SESSION, "duplicate", None, tx));
    let sessions = &rt.state.preview.sessions;
    let entry = &sessions[&PreviewKey::new("duplicate", SESSION)];
    assert_eq!(entry.target_url, NEXT);
    assert!(entry.history.can_back() && entry.loading && !entry.can_navigate_resolved());
    assert!(entry.proxy_capability.is_none());
    assert_eq!(sessions[&direct()].proxy_capability.as_deref(), Some("cap"));
}

fn docs() -> SideCar {
    SideCar {
        id: "docs".into(),
        name: "Docs".into(),
        port: 4000,
        insecure: true,
        prefix_mode: PrefixMode::Strip,
        status: SideCarStatus::Running,
        created_at: "t".into(),
        updated_at: "t".into(),
    }
}

fn sidecar_navigation(steps: &[(&str, bool, bool)]) -> Runtime<State> {
    let mut rt = runtime(test_state());
    let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let sidecar = SideCarPreview::new(docs(), backend, false);
    let key = sidecar.platform_key();
    rt.state.preview.active_sidecar = Some(sidecar);
    rt.update(|s, tx| {
        for &(path, can_go_back, can_go_forward) in steps {
            let sc = s.preview.active_sidecar.as_ref().unwrap();
            let url = sc.resolve_relative_path(path);
            apply_sidecar_events(
                s,
                &key,
                vec![
                    WebViewEvent::SourceChanged(url),
                    WebViewEvent::HistoryChanged {
                        can_go_back,
                        can_go_forward,
                    },
                ],
                tx,
            );
        }
    });
    rt
}

#[test]
fn sidecar_return_to_root_does_not_create_another_back_step() {
    let rt = sidecar_navigation(&[("next", true, false), ("/", false, true)]);
    let sc = rt.state.preview.active_sidecar.as_ref().unwrap();
    assert_eq!(sc.current_url, sc.sidecar.shell_url(&sc.backend.base));
    assert!(!sc.native_can_back && sc.native_can_forward);
    assert!(!sc.history.can_back(), "journal at root: {:?}", sc.history);
    assert!(sc.history.can_forward());
}

#[test]
fn sidecar_link_to_the_next_url_drops_the_old_forward_branch() {
    let mut rt = sidecar_navigation(&[
        ("b", true, false),
        ("c", true, false),
        ("b", true, true),
        ("/", false, true),
        ("b", true, false),
    ]);
    rt.update(go_forward);
    let sc = rt.state.preview.active_sidecar.as_ref().unwrap();
    assert_eq!(sc.current_url, sc.resolve_relative_path("b"));
    assert!(sc.history.can_back() && !sc.history.can_forward());
}

#[test]
fn sidecar_forward_traversal_keeps_the_rest_of_the_branch() {
    let mut rt = sidecar_navigation(&[
        ("b", true, false),
        ("c", true, false),
        ("b", true, true),
        ("/", false, true),
        ("b", true, true),
    ]);
    rt.update(go_forward);
    let sc = rt.state.preview.active_sidecar.as_ref().unwrap();
    assert_eq!(sc.current_url, sc.resolve_relative_path("c"));
}

enum SourceEvent {
    Absent,
    BeforeHistory,
    AfterHistory,
}

impl SourceEvent {
    fn split(self, url: &str, can_go_back: bool, can_go_forward: bool) -> Vec<WebViewEvent> {
        let source = WebViewEvent::SourceChanged(url.into());
        let history = WebViewEvent::HistoryChanged {
            can_go_back,
            can_go_forward,
        };
        match self {
            Self::Absent => vec![history],
            Self::BeforeHistory => vec![source, history],
            Self::AfterHistory => vec![history, source],
        }
    }
}

fn split_sidecar_step(
    rt: &mut Runtime<State>,
    order: SourceEvent,
    path: &str,
    back: bool,
    forward: bool,
) {
    let sc = rt.state.preview.active_sidecar.as_ref().unwrap();
    let key = sc.platform_key();
    let url = sc.resolve_relative_path(path);
    for event in order.split(&url, back, forward) {
        rt.update(|s, tx| apply_sidecar_events(s, &key, vec![event], tx));
    }
    let sc = rt.state.preview.active_sidecar.as_ref().unwrap();
    assert_eq!(sc.current_url, url);
}

fn sidecar_return_to_a(order: SourceEvent, traversal: bool) -> Runtime<State> {
    let mut rt = sidecar_navigation(&[("b", true, false)]);
    split_sidecar_step(&mut rt, order, "/", !traversal, traversal);
    rt.update(go_back);
    rt
}

fn assert_back_stops_at_root(order: SourceEvent) {
    let mut rt = sidecar_return_to_a(order, true);
    let sc = rt.state.preview.active_sidecar.as_ref().unwrap();
    assert_eq!(sc.current_url, sc.resolve_relative_path("/"));
    assert!(!sc.history.can_back() && sc.history.can_forward());
    rt.update(go_forward);
    let sc = rt.state.preview.active_sidecar.as_ref().unwrap();
    assert_eq!(sc.current_url, sc.resolve_relative_path("b"));
}

#[test]
fn sidecar_split_source_then_history_stops_back_at_root() {
    assert_back_stops_at_root(SourceEvent::BeforeHistory);
}

#[test]
fn sidecar_split_history_then_source_stops_back_at_root() {
    assert_back_stops_at_root(SourceEvent::AfterHistory);
}

#[test]
fn sidecar_split_new_link_to_root_keeps_b_in_back() {
    let rt = sidecar_return_to_a(SourceEvent::BeforeHistory, false);
    let sc = rt.state.preview.active_sidecar.as_ref().unwrap();
    assert_eq!(sc.current_url, sc.resolve_relative_path("b"));
}

fn assert_new_branch_after_back(back: SourceEvent, link: SourceEvent) {
    let mut rt = sidecar_navigation(&[("b", true, false)]);
    split_sidecar_step(&mut rt, back, "/", false, true);
    split_sidecar_step(&mut rt, link, "c", true, false);
    for _ in 0..2 {
        rt.update(go_back);
        let sc = rt.state.preview.active_sidecar.as_ref().unwrap();
        assert_eq!(sc.current_url, sc.resolve_relative_path("/"));
    }
    rt.update(go_forward);
    let sc = rt.state.preview.active_sidecar.as_ref().unwrap();
    assert_eq!(sc.current_url, sc.resolve_relative_path("c"));
    assert!(!sc.history.can_forward());
}

#[test]
fn sidecar_successive_history_first_steps_do_not_revive_b() {
    assert_new_branch_after_back(SourceEvent::AfterHistory, SourceEvent::AfterHistory);
}

#[test]
fn sidecar_successive_source_first_steps_do_not_revive_b() {
    assert_new_branch_after_back(SourceEvent::BeforeHistory, SourceEvent::BeforeHistory);
}

#[test]
fn sidecar_successive_steps_can_change_event_order() {
    assert_new_branch_after_back(SourceEvent::BeforeHistory, SourceEvent::AfterHistory);
    assert_new_branch_after_back(SourceEvent::AfterHistory, SourceEvent::BeforeHistory);
}

#[test]
fn sidecar_successive_completion_does_not_consume_the_next_source() {
    let mut rt = sidecar_navigation(&[("b", true, false)]);
    rt.update(|s, tx| {
        let key = s.preview.active_sidecar.as_ref().unwrap().platform_key();
        let completed = WebViewEvent::NavigationCompleted {
            success: true,
            can_go_back: true,
            can_go_forward: false,
        };
        apply_sidecar_events(s, &key, vec![completed], tx);
    });
    split_sidecar_step(&mut rt, SourceEvent::BeforeHistory, "/", false, true);
    rt.update(go_back);
    let sc = rt.state.preview.active_sidecar.as_ref().unwrap();
    assert_eq!(sc.current_url, sc.resolve_relative_path("/"));
}

fn assert_same_url_branch(order: SourceEvent) {
    let mut rt = sidecar_navigation(&[("b", true, false), ("c", true, false), ("b", true, true)]);
    let sc = rt.state.preview.active_sidecar.as_ref().unwrap();
    let b = sc.resolve_relative_path("b");
    assert_eq!(sc.current_url, b);
    assert!(sc.history.can_forward());
    split_sidecar_step(&mut rt, order, "b", true, false);
    rt.update(go_forward);
    let sc = rt.state.preview.active_sidecar.as_ref().unwrap();
    assert_eq!(sc.current_url, b);
    assert!(sc.history.can_back() && !sc.history.can_forward());
}

#[test]
fn same_url_push_with_history_only_drops_forward() {
    assert_same_url_branch(SourceEvent::Absent);
}

#[test]
fn same_url_push_with_source_then_history_drops_forward() {
    assert_same_url_branch(SourceEvent::BeforeHistory);
}

#[test]
fn same_url_push_with_history_then_source_drops_forward() {
    assert_same_url_branch(SourceEvent::AfterHistory);
}

const THIRD: &str = "http://localhost:3000/c";

fn session_back_at_b() -> Runtime<State> {
    let mut rt = runtime(test_state());
    rt.update(|s, tx| {
        open_session_preview(s, SESSION, "direct", Some(START), tx);
        for (url, can_go_forward) in [(NEXT, false), (THIRD, false), (NEXT, true)] {
            apply_session_events(
                s,
                &direct(),
                vec![
                    WebViewEvent::SourceChanged(url.into()),
                    WebViewEvent::HistoryChanged {
                        can_go_back: true,
                        can_go_forward,
                    },
                ],
                tx,
            );
        }
        assert!(s.preview.sessions[&direct()].history.can_forward());
    });
    rt
}

fn reopened_session_at_b() -> Runtime<State> {
    let mut rt = session_back_at_b();
    rt.update(close_active);
    rt.update(toggle_active_session);
    rt.update(|s, tx| {
        apply_session_events(
            s,
            &direct(),
            vec![WebViewEvent::HistoryChanged {
                can_go_back: false,
                can_go_forward: false,
            }],
            tx,
        );
    });
    let entry = &rt.state.preview.sessions[&direct()];
    assert_eq!(entry.target_url, NEXT);
    assert!(entry.can_forward(true));
    rt
}

#[test]
fn fresh_native_history_on_reopen_keeps_saved_forward() {
    let mut rt = reopened_session_at_b();
    rt.update(go_forward);
    assert_eq!(rt.state.preview.sessions[&direct()].target_url, THIRD);
}

fn assert_push_after_reopen(order: SourceEvent) {
    let mut rt = reopened_session_at_b();
    for event in order.split(NEXT, true, false) {
        rt.update(|s, tx| apply_session_events(s, &direct(), vec![event], tx));
    }
    let entry = rt.state.preview.sessions.get_mut(&direct()).unwrap();
    assert!(
        !entry.can_forward(true),
        "C is still available after pushState at B"
    );
    assert!(entry.restore_native_step(true).is_none());
    assert_eq!(entry.restore_native_step(false).as_deref(), Some(START));
    assert_eq!(entry.history.forward(), Some(NEXT));
    assert_eq!(entry.history.forward(), None);
}

#[test]
fn same_url_push_after_reopen_history_only_drops_saved_forward() {
    assert_push_after_reopen(SourceEvent::Absent);
}

#[test]
fn same_url_push_after_reopen_source_then_history_drops_saved_forward() {
    assert_push_after_reopen(SourceEvent::BeforeHistory);
}

#[test]
fn same_url_push_after_reopen_history_then_source_drops_saved_forward() {
    assert_push_after_reopen(SourceEvent::AfterHistory);
}

#[test]
fn same_url_push_does_not_restore_the_discarded_page_on_reopen() {
    let mut rt = session_back_at_b();
    rt.update(|s, tx| {
        apply_session_events(
            s,
            &direct(),
            vec![WebViewEvent::HistoryChanged {
                can_go_back: true,
                can_go_forward: false,
            }],
            tx,
        );
    });
    rt.update(close_active);
    rt.update(toggle_active_session);
    rt.update(go_forward);
    let entry = &rt.state.preview.sessions[&direct()];
    assert_eq!(entry.target_url, NEXT);
    assert!(entry.history.can_back() && !entry.history.can_forward());
}

#[test]
fn only_a_plain_strip_sidecar_of_this_computers_server_is_direct() {
    let local = Backend::unauthenticated("http://127.0.0.1:9898/").unwrap();
    let pin = "ab".repeat(32).try_into().unwrap();
    let pinned =
        Backend::connect_with_pinned_device_cookie("https://127.0.0.1:9", "fixture", Some(&pin))
            .unwrap();
    let url = |sidecar, backend: &Backend, own| {
        SideCarPreview::new(sidecar, backend.clone(), own).current_url
    };
    let proxy = "http://127.0.0.1:9898/sidecars/docs/";
    assert_eq!(url(docs(), &local, true), "http://127.0.0.1:4000/");
    assert_eq!(url(docs(), &local, false), proxy);
    let https = SideCar {
        insecure: false,
        ..docs()
    };
    let preserve = SideCar {
        prefix_mode: PrefixMode::Preserve,
        ..docs()
    };
    // The proxy refuses CodeNomad's own port.
    let own_port = SideCar {
        port: 9898,
        ..docs()
    };
    let default_port = SideCar { port: 80, ..docs() };
    for sidecar in [https, preserve, own_port, default_port] {
        assert_eq!(url(sidecar, &local, true), proxy);
    }
    assert_eq!(url(docs(), &pinned, true), "");

    let sc = SideCarPreview::new(docs(), local, true);
    let page = sc.resolve_relative_path("../a?b=1#c");
    assert_eq!(page, "http://127.0.0.1:4000/a?b=1#c");
    assert_eq!(sc.display_path_from_url(&page), "/a?b=1#c");
    assert_eq!(
        sc.display_path_from_url("http://localhost:4000/a?b"),
        "/a?b"
    );
    assert_eq!(sc.display_path_from_url("http://127.0.0.1:40001/a"), "/");
}

#[test]
fn a_direct_sidecar_needs_the_server_this_app_runs_and_follows_its_port() {
    let backend = Backend::unauthenticated("http://127.0.0.1:9898/").unwrap();
    let opened = |own: bool| {
        let mut l = crate::launcher::Launcher::fixture();
        if own {
            l.set_fixture_host(platform::LocalHost::fixture(|| {
                platform::ManagedRenewal::Denied
            }));
        }
        l.connection = Some(backend.clone());
        let mut s = test_state();
        s.screen = crate::Screen::Chat {
            launcher: Some(Box::new(l)),
        };
        let mut rt = runtime(s);
        rt.update(|s, tx| assert!(open_sidecar(s, docs(), tx)));
        rt
    };
    let shown = |rt: &Runtime<State>| {
        let active = rt.state.preview.active_sidecar.as_ref().unwrap();
        (active.current_url.clone(), active.platform_key())
    };
    // A loopback address without a server of our own may be a tunnel.
    let proxied = shown(&opened(false)).0;
    assert_eq!(proxied, "http://127.0.0.1:9898/sidecars/docs/");

    let mut rt = opened(true);
    let before = shown(&rt);
    assert_eq!(before.0, "http://127.0.0.1:4000/");
    let mut saved = docs();
    saved.status = SideCarStatus::Stopped;
    on_sidecar_updated(&mut rt.state, Some(&backend.client_id), &saved);
    assert_eq!(shown(&rt), before);
    saved.port = 4200;
    on_sidecar_updated(&mut rt.state, Some(&backend.client_id), &saved);
    let moved = shown(&rt);
    assert_eq!(moved.0, "http://127.0.0.1:4200/");
    assert_ne!(moved.1, before.1, "the old view is locked to the old port");
    saved.prefix_mode = PrefixMode::Preserve;
    on_sidecar_updated(&mut rt.state, Some(&backend.client_id), &saved);
    assert_eq!(shown(&rt).0, proxied);
}

#[test]
fn a_direct_sidecar_view_gets_no_codenomad_cookie() {
    let backend = platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = stream.read(&mut [0; 4096]).await.unwrap();
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nSet-Cookie: codenomad_session=secret; Path=/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await
                .unwrap();
        });
        // The app's own server uses this jar, which ignores ports.
        let backend = Backend::unauthenticated(&base).unwrap();
        backend.client.get(&base).send().await.unwrap();
        server.await.unwrap();
        backend
    });
    let seeds = |own| {
        let sc = SideCarPreview::new(docs(), backend.clone(), own);
        let path = sc.allowed_path();
        let config = super::super::host_common::create_config(
            codenomad_desktop_webview::ParentWindow::Wayland,
            ViewKind::SideCar,
            Default::default(),
            [0; 16],
            &sc.current_url,
            None,
            false,
            Some((&backend, &path)),
        );
        (config.initial_cookies.len(), config.allowed_path_prefix)
    };
    assert_eq!(seeds(false), (1, Some("/sidecars/docs".into())));
    // Still locked to its own origin.
    assert_eq!(seeds(true), (0, Some(String::new())));
}

#[test]
fn pinned_direct_sidecar_retires_late_content_on_endpoint_change() {
    let pin = "ab".repeat(32).try_into().unwrap();
    let backend = Backend::connect_with_pinned_device_cookie(
        "https://127.0.0.1:9",
        "fixture_device",
        Some(&pin),
    )
    .unwrap();
    let mut s = test_state();
    let mut sc = SideCarPreview::new(docs(), backend.clone(), false);
    sc.remote.as_mut().unwrap().verified = true;
    let (out, rx) = bounded(1);
    s.preview.sidecar_flight = Some((sc.platform_key(), backend.clone(), rx));
    s.preview.active_sidecar = Some(sc);
    let mut saved = docs();
    saved.port = 4200;
    on_sidecar_updated(&mut s, Some("unrelated"), &saved);
    assert!(s.preview.sidecar_flight.is_some());
    on_sidecar_updated(&mut s, Some(&backend.client_id), &saved);
    out.try_send(Ok(PreviewSession {
        direct: false,
        token: "old".into(),
        capability: Some("old-cap".into()),
        bridge: None,
        target_url: "http://127.0.0.1:4000/".into(),
        proxy_url: "/previews/old/".into(),
        created_at: "t".into(),
        session_id: "sidecar:docs".into(),
    }))
    .unwrap();
    poll_sidecar_content(&mut s);
    let active = s.preview.active_sidecar.as_ref().unwrap();
    assert!(active.current_url.is_empty(), "old port became visible");
    assert_eq!(active.sidecar.port, 4200);
    assert!(!active.remote.as_ref().unwrap().verified);
    assert_eq!(s.preview.draining_proxy_flights.len(), 1);
}

#[test]
fn saved_sidecar_endpoint_rejects_late_content_before_registration_reply() {
    let (backend, listener) = relay();
    let mut s = test_state();
    let mut sc = SideCarPreview::new(docs(), backend.clone(), false);
    sc.remote.as_mut().unwrap().verified = true;
    let (out, rx) = bounded(1);
    s.preview.sidecar_flight = Some((sc.platform_key(), backend.clone(), rx));
    s.preview.active_sidecar = Some(sc);
    let mut saved = docs();
    saved.port = 4200;
    let mut tx = Tx::default();
    apply_remote_sidecar_change(&mut s, &backend, "docs", Some(&saved), &mut tx);
    platform::block_on(crate::files::test_http::wait(async {
        let (mut list, _) = listener.accept().await.unwrap();
        let mut buf = [0; 4096];
        let n = list.read(&mut buf).await.unwrap();
        assert!(buf[..n].starts_with(b"GET /api/backends/fixture/api/sidecars "));
        out.try_send(Ok(PreviewSession {
            direct: false,
            token: "old".into(),
            capability: Some("old-cap".into()),
            bridge: None,
            target_url: "http://127.0.0.1:4000/".into(),
            proxy_url: "/previews/old/".into(),
            created_at: "t".into(),
            session_id: "sidecar:docs".into(),
        }))
        .unwrap();
        poll(&mut s, &mut tx);
        assert!(
            s.preview
                .active_sidecar
                .as_ref()
                .unwrap()
                .current_url
                .is_empty(),
            "old port became visible"
        );
        let (mut release, _) = listener.accept().await.unwrap();
        let n = release.read(&mut buf).await.unwrap();
        let request = String::from_utf8_lossy(&buf[..n]);
        assert!(request.starts_with("DELETE ") && request.contains("/old-cap "));
        release
            .write_all(b"HTTP/1.1 204 No Content\r\n\r\n")
            .await
            .unwrap();
        let body = r#"{"sidecars":[{"id":"docs","kind":"port","name":"Docs","port":4200,"insecure":true,"prefixMode":"strip","status":"running"}]}"#;
        list.write_all(format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ).as_bytes()).await.unwrap();
        while !poll_remote_registration(&mut s, &mut tx) {
            tokio::task::yield_now().await;
        }
        assert_eq!(
            s.preview.active_sidecar.as_ref().unwrap().sidecar.port,
            4200
        );
        assert!(s.preview.sidecar_flight.is_some());
    }));
}

#[test]
fn removed_remote_sidecar_closes_when_other_tab_finishes_opening() {
    use crate::{launcher, workspace};
    let (backend, _listener) = relay();
    let (other, _other_listener) = relay();
    let mut s = crate::init();
    s.screen = crate::Screen::Launcher(Box::new(launcher::Launcher::fixture()));
    let mut ui = workspace::Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    let mut tx = Tx::default();
    assert!(workspace::open_remote_sidecar_in_tab(
        &mut s,
        docs(),
        backend.clone(),
        &mut tx
    ));
    assert!(workspace::open_remote_sidecar_in_tab(
        &mut s,
        docs(),
        other.clone(),
        &mut tx
    ));
    workspace::new_tab(&mut s, &mut tx);
    s.screen.launcher_mut().unwrap().pending = true;
    apply_remote_sidecar_change(&mut s, &backend, "docs", None, &mut tx);
    workspace::close_unlisted_sidecar_tabs(&mut s, &mut tx);
    assert!(workspace::open_tab_for_remote_sidecar(&s, &backend, "docs").is_some());
    s.screen.launcher_mut().unwrap().pending = false;
    workspace::close_unlisted_sidecar_tabs(&mut s, &mut tx);
    assert!(workspace::open_tab_for_remote_sidecar(&s, &other, "docs").is_some());
    assert!(workspace::open_tab_for_remote_sidecar(&s, &backend, "docs").is_none());
}

#[test]
fn refresh_retries_failed_remote_sidecar_creation() {
    let (backend, listener) = relay();
    let mut rt = runtime(test_state());
    let sc = SideCarPreview::new(docs(), backend.clone(), false);
    let (out, rx) = bounded(1);
    out.try_send(Err(PreviewError::RequestFailed(Some(503))))
        .unwrap();
    rt.state.preview.sidecar_flight = Some((sc.platform_key(), backend, rx));
    rt.state.preview.active_sidecar = Some(sc);
    assert!(poll_sidecar_content(&mut rt.state));
    assert!(
        rt.state
            .preview
            .active_sidecar
            .as_ref()
            .unwrap()
            .error
            .is_some()
    );
    let retry = |rt: &mut Runtime<State>, body: &str| {
        rt.update(reload);
        assert!(rt.state.preview.sidecar_flight.is_none());
        platform::block_on(crate::files::test_http::wait(async {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0; 4096];
            let n = stream.read(&mut buf).await.unwrap();
            assert!(buf[..n].starts_with(b"GET /api/backends/fixture/api/sidecars "));
            stream.write_all(format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ).as_bytes()).await.unwrap();
            while !poll_remote_registration(&mut rt.state, &mut Tx::default()) {
                tokio::task::yield_now().await;
            }
        }));
    };
    retry(
        &mut rt,
        r#"{"sidecars":[{"id":"docs","port":99999},{"id":"api","kind":"port","name":"Api","port":4200,"insecure":true,"prefixMode":"strip","status":"running"}]}"#,
    );
    assert!(rt.state.preview.active_sidecar.is_some());
    assert!(rt.state.preview.sidecar_flight.is_none());
    retry(
        &mut rt,
        r#"{"sidecars":[{"id":"docs","kind":"port","name":"Docs","port":4200,"insecure":true,"prefixMode":"strip","status":"running"}]}"#,
    );
    assert_eq!(
        rt.state
            .preview
            .active_sidecar
            .as_ref()
            .unwrap()
            .sidecar
            .port,
        4200
    );
    assert!(
        rt.state.preview.sidecar_flight.is_some(),
        "Refresh must request content again"
    );
}
