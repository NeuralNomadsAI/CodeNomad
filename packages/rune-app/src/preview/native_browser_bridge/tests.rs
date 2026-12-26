use super::super::WebViewEvent;
use super::{
    dispatch::dispatch,
    poll::{confirm, lease_valid},
    *,
};
use rune::Tx;
use serde_json::json;

#[test]
fn a_new_document_and_replaced_registration_invalidates_a_preview_witness() {
    let mut preview = Document::new();
    let initial = preview.witness();
    preview.observe(&WebViewEvent::NavigationStarting(
        "https://example.test/".into(),
    ));
    assert!(preview.loading);
    assert_ne!(preview.witness(), initial);
    preview.observe(&WebViewEvent::SourceChanged("https://example.test/".into()));
    let current = preview.witness();
    preview.observe(&WebViewEvent::NavigationCompleted {
        success: true,
        can_go_back: false,
        can_go_forward: false,
    });
    assert!(!preview.loading);
    assert_eq!(preview.witness(), current);
    assert_ne!(Document::new().witness(), current);
}

#[test]
fn a_proxied_document_tells_the_agent_its_site_address() {
    let content = "http://cap.preview.localhost:4999/previews/tok";
    let mut preview = Document::new();
    let evaluate = PageOp::Evaluate {
        script: "location.origin".into(),
        handle: None,
        deadline: Instant::now(),
    };
    assert_eq!(preview.page_op_refusal(&evaluate), None);
    preview.site = super::super::bridge::Site::new(content, "http://localhost:3000/", "tok");
    assert_eq!(
        preview.page_op_refusal(&evaluate),
        Some("JavaScript evaluation is not supported in proxied previews")
    );
    assert_eq!(preview.page_op_refusal(&PageOp::Tree), None);
    preview.observe(&WebViewEvent::SourceChanged(format!("{content}/a")));
    assert_eq!(preview.url, "http://localhost:3000/a");
    assert!(preview.observes(&format!("{content}/a")));
    assert!(!preview.observes(&format!("{content}/a#section")));
    assert!(!preview.observes("http://old.preview.localhost:4999/previews/old/a"));
    // The page it replaced can no longer name itself.
    let current = preview.witness();
    preview.observe(&WebViewEvent::SourceChanged(
        "http://old.preview.localhost:4999/previews/old/".into(),
    ));
    assert_eq!(
        (preview.url.as_str(), preview.witness()),
        ("http://localhost:3000/a", current)
    );
    assert_eq!(
        preview.text(&format!(r#"{{"href":"{content}/b"}}"#)),
        r#"{"href":"http://localhost:3000/b"}"#
    );
    let public = "https://example.org/results?q=1#item";
    preview.observe(&WebViewEvent::SourceChanged(public.into()));
    assert!(preview.off_site);
    preview.confirm_link(public);
    assert!(preview.observes(public));
    assert!(!preview.off_site);
    preview.observe(&WebViewEvent::SourceChanged("http://127.0.0.1:631/".into()));
    assert!(preview.off_site);
    preview.observe(&WebViewEvent::SourceChanged(format!("{content}/a")));
    assert!(!preview.off_site);
}

fn isolated_bridge(wake: Wake) -> Bridge {
    let (sender, inbox) = bounded(CAPACITY);
    Bridge {
        delivery: Delivery(sender, wake),
        inbox,
        pages: HashMap::new(),
        next_lease: 0,
    }
}

fn parked_held_session(
    s: &mut State,
    bridge: &mut Bridge,
    tab: &str,
    backend: &Backend,
    session: &str,
    url: &str,
) -> (u64, std::rc::Rc<std::cell::Cell<usize>>) {
    let session_backend = Backend {
        session: session.to_owned(),
        ..backend.clone()
    };
    s.preview
        .native_browser_hold
        .seed_passive_hold_for_test(tab, session_backend.clone());
    let page = PreviewKey::new(tab, session);
    let closes = parked_host_with_close_counter(s, &page, url);
    let doc = s.preview.parked.get_mut(&page).unwrap().document_mut();
    doc.registration = format!("reg-{session}");
    doc.ready = true;
    doc.url = url.to_owned();
    let witness = doc.witness();

    bridge.next_lease += 1;
    let lease_id = bridge.next_lease;
    let lease = Lease {
        id: lease_id,
        params: json!({ "sessionID": session }),
        holder: (tab.to_owned(), session_backend),
        view: View::Main,
        page: page.clone(),
        registration: format!("reg-{session}"),
        document: witness,
        expires: Instant::now() + Duration::from_secs(60),
        cancelled: Arc::new(|| false),
        file_chooser_intercepted: false,
        measured_input: None,
        inflight: None,
    };
    assert!(lease_valid(s, &lease, false));
    bridge.pages.insert(
        page,
        Work {
            flight: None,
            lease: Some(lease),
        },
    );
    (lease_id, closes)
}

fn parked_host_with_close_counter(
    s: &mut State,
    page: &PreviewKey,
    url: &str,
) -> std::rc::Rc<std::cell::Cell<usize>> {
    let mut entry = super::super::SessionPreview::new(url.to_owned(), false);
    entry.open = true;
    s.preview.sessions.insert(page.clone(), entry);
    let host = s.preview.parked.ensure_slot(page);
    host.ensure(
        None,
        (ViewKind::WebPreview, page.clone()),
        url,
        false,
        None,
        Default::default(),
        s.wake.clone(),
    );
    let closes = std::rc::Rc::new(std::cell::Cell::new(0));
    host.track_close_for_test(std::rc::Rc::clone(&closes));
    closes
}

fn connected_project_state() -> (State, Backend, String) {
    let mut s = crate::init();
    let mut l = crate::launcher::Launcher::fixture();
    l.set_fixture_host(crate::platform::LocalHost::fixture(|| {
        crate::platform::ManagedRenewal::Denied
    }));
    let project = crate::catalog::Project {
        id: "ws-1".into(),
        path: "/project".into(),
        temporary: false,
    };
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    l.connection = Some(backend.clone());
    l.project = Some(project.clone());
    s.screen = crate::Screen::Chat {
        launcher: Some(Box::new(l)),
    };
    let mut ui = crate::workspace::Ui::new();
    ui.mark_ready();
    s.workspace = Some(ui);
    crate::workspace::opened(&mut s, &project);
    backend.workspace = project.id;
    backend.session = "ses_active".into();
    crate::workspace::bound(&mut s, &backend);
    s.composer.picker.bind(backend.clone());
    let tab = super::super::active_tab_key(&s);
    (s, backend, tab)
}

#[test]
fn a_live_agent_lease_follows_detach_and_redock_behind_another_conversation() {
    use super::super::{detached, native_browser_views};
    let (mut s, backend, tab) = connected_project_state();
    let mut bridge = isolated_bridge(s.wake.clone());
    let session = &backend.session;
    let (lease_id, closes) = parked_held_session(
        &mut s,
        &mut bridge,
        &tab,
        &backend,
        session,
        "https://example.test/one",
    );
    let page = PreviewKey::new(&*tab, &**session);
    s.preview.shown.insert(page.clone());
    native_browser_views::select(&mut s, ViewKind::WebPreview, &page);
    s.preview.native_browser_bridge = Some(bridge);
    let mut rt = rune::Runtime::new(
        s,
        |_, _| rune::el(),
        (800.0, 600.0),
        rune::Env::new(true, 1.0),
    );
    let check = |s: &State, view: View| {
        let bridge = s.preview.native_browser_bridge.as_ref().unwrap();
        let lease = bridge.pages[&page].lease.as_ref().unwrap();
        assert_eq!(lease.id, lease_id);
        assert!(lease.view == view && lease_valid(s, lease, false));
        assert_eq!(closes.get(), 0);
    };
    rt.update(|s, tx| {
        detached::detach_active(s, tx);
        poll(s, tx);
    });
    check(&rt.state, View::Floating);
    let other = Backend {
        session: "ses_other".into(),
        ..backend.clone()
    };
    crate::workspace::bound(&mut rt.state, &other);
    rt.state.composer.picker.bind(other.clone());
    rt.update(|s, tx| {
        super::super::open_session_preview(s, &other.session, &tab, None, tx);
        detached::redock(s, tx);
        poll(s, tx);
    });
    assert!(
        rt.state
            .preview
            .is_target(ViewKind::WebPreview, &PreviewKey::new(&*tab, "ses_other"))
    );
    assert!(rt.state.preview.parked.contains_key(&page));
    check(&rt.state, View::Main);
    native_browser_views::select(&mut rt.state, ViewKind::WebPreview, &page);
    check(&rt.state, View::Main);
}

#[test]
fn bridge_poll_protects_held_parked_views_during_open_on_fifth_session() {
    let (mut s, backend, tab) = connected_project_state();
    let mut bridge = isolated_bridge(s.wake.clone());
    let mut closes = Vec::new();
    for i in 0..super::super::native_browser_views::MAX_PARKED_VIEWS {
        let session = format!("ses_{i}");
        let url = format!("https://example.test/{i}");
        let (_, count) = parked_held_session(&mut s, &mut bridge, &tab, &backend, &session, &url);
        closes.push(count);
    }

    // Route a 5th background session (`ses_4`) with a passive hold (no recent_until) and send `open`.
    let fifth_backend = Backend {
        session: "ses_4".into(),
        ..backend.clone()
    };
    s.preview
        .native_browser_hold
        .seed_passive_hold_for_test(&tab, fifth_backend.clone());
    let (reply_tx, reply_rx) = bounded(1);
    bridge
        .delivery
        .0
        .try_send(Message::Request(Request {
            method: "browser.execute".into(),
            params: json!({
                "sessionID": "ses_4",
                "command": { "action": "open", "url": "https://example.test/4" },
            }),
            holder: (tab.clone(), fifth_backend),
            expires: Instant::now() + Duration::from_secs(30),
            cancelled: Arc::new(|| false),
            reply: reply_tx,
        }))
        .unwrap();
    s.preview.native_browser_bridge = Some(bridge);

    let mut rt = rune::Runtime::new(
        s,
        |_, _| rune::el(),
        (800.0, 600.0),
        rune::Env::new(true, 1.0),
    );
    rt.update(|s, tx| {
        let _ = poll(s, tx);
    });

    // Request was dispatched and none of the 4 Bridge-held parked views were evicted.
    assert!(reply_rx.try_recv().is_ok());
    assert!(!rt.state.preview.parked.is_eviction_suspended());
    assert_eq!(
        rt.state.preview.parked.len(),
        super::super::native_browser_views::MAX_PARKED_VIEWS
    );
    for (i, count) in closes.iter().enumerate() {
        let session = format!("ses_{i}");
        assert!(
            rt.state
                .preview
                .parked
                .contains_key(&PreviewKey::new(&*tab, &*session)),
            "Bridge-held {session} must not be evicted while Bridge is extracted during poll()"
        );
        assert_eq!(count.get(), 0);
    }
}

fn history_fixture() -> (State, Backend) {
    let (mut s, backend, tab) = connected_project_state();
    let session = &backend.session;
    let url = "https://same.test/step";
    s.preview
        .native_browser_hold
        .seed_passive_hold_for_test(&tab, backend.clone());
    s.preview.sessions.insert(
        PreviewKey::new(&*tab, &**session),
        super::super::SessionPreview::new(url.into(), false),
    );
    s.preview.platform = PlatformHost::preview_for_test(&tab, session);
    let doc = s.preview.platform.document_mut();
    doc.observe(&WebViewEvent::Ready);
    doc.observe(&WebViewEvent::NavigationStarting(url.into()));
    doc.observe(&WebViewEvent::SourceChanged(url.into()));
    doc.observe(&WebViewEvent::NavigationCompleted {
        success: true,
        can_go_back: true,
        can_go_forward: true,
    });
    (s, backend)
}

fn start_history(
    s: &mut State,
    tx: &mut Tx,
    backend: &Backend,
    action: &str,
    mut from: Value,
) -> (Navigation, Receiver<Reply>) {
    let (reply, result) = bounded(1);
    let request = Request {
        method: "browser.execute".into(),
        params: json!({"sessionID":backend.session, "target":s.preview.platform.document().witness(), "command":{"action":action}}),
        holder: (super::super::active_tab_key(s), backend.clone()),
        expires: Instant::now() + Duration::from_secs(30),
        cancelled: Arc::new(|| false),
        reply,
    };
    from["url"] = json!(s.preview.platform.document().url);
    s.preview.platform.history_for_test = Some(from);
    let mut bridge = isolated_bridge(s.wake.clone());
    assert!(dispatch(s, tx, &mut bridge, request));
    let work = bridge.pages.values_mut().next().unwrap();
    let pending = confirm(s, work.flight.take().unwrap()).expect("wait for the native move");
    (pending, result)
}

#[test]
fn back_is_not_confirmed_by_a_reload_of_the_origin() {
    history_full_load("back", 7, false, false);
}

#[test]
fn forward_is_not_confirmed_by_a_replacement_document() {
    history_full_load("forward", 9, true, false);
}

#[test]
fn history_can_reach_a_different_document() {
    history_full_load("back", 6, true, true);
    history_full_load("forward", 7, false, true);
}

fn history_full_load(action: &str, arrived: i64, drain_start: bool, success: bool) {
    let (s, backend) = history_fixture();
    let target = s.preview.platform.document().witness();
    let mut rt = rune::Runtime::new(
        s,
        |_, _| rune::el(),
        (800.0, 600.0),
        rune::Env::new(true, 1.0),
    );
    rt.update(|s, tx| {
        let back = action == "back";
        let (mut flight, result) = start_history(
            s,
            tx,
            &backend,
            action,
            if back {
                json!({"back":6,"current":7,"forward":8})
            } else {
                json!({"back":4,"current":6,"forward":7})
            },
        );
        let url = if arrived == 7 && back {
            "https://same.test/step"
        } else {
            "https://same.test/other"
        };
        s.preview
            .platform
            .document_mut()
            .observe(&WebViewEvent::NavigationStarting(url.into()));
        if drain_start {
            flight = confirm(s, flight).expect("still loading");
        }
        let doc = s.preview.platform.document_mut();
        doc.observe(&WebViewEvent::SourceChanged(url.into()));
        doc.observe(&WebViewEvent::NavigationCompleted {
            success: true,
            can_go_back: true,
            can_go_forward: true,
        });
        s.preview.platform.history_for_test = Some(if back {
            json!({"current":arrived, "url":url, "forward":if arrived == 7 { 8 } else { 7 }})
        } else {
            json!({"back":6, "current":arrived, "url":url})
        });
        let pending = confirm(s, flight);
        if success {
            assert!(pending.is_none());
            let response = result.try_recv().unwrap().unwrap();
            assert_eq!(response["url"], url);
            assert_ne!(response["target"], target);
        } else {
            assert!(pending.is_none());
            assert!(
                result.try_recv().unwrap().is_err(),
                "{action} accepted {arrived}"
            );
        }
    });
}

#[test]
fn pending_history_index_cannot_confirm_a_cancelled_back() {
    let (s, backend) = history_fixture();
    let mut rt = rune::Runtime::new(
        s,
        |_, _| rune::el(),
        (800.0, 600.0),
        rune::Env::new(true, 1.0),
    );
    rt.update(|s, tx| {
        let origin = json!({"back":6, "current":7, "url":"https://same.test/step"});
        let (flight, result) = start_history(s, tx, &backend, "back", origin.clone());
        s.preview.platform.history_for_test = Some(json!({
            "current":6, "forward":7, "url":"https://same.test/step", "pending":true,
        }));
        let pending = confirm(s, flight).expect("pending index");
        s.preview.platform.history_for_test = Some(origin);
        let mut pending = confirm(s, pending).expect("cancelled");
        pending.request.expires = Instant::now();
        assert!(confirm(s, pending).is_none());
        assert!(result.try_recv().unwrap().is_err());
    });
}

#[test]
fn history_waits_for_the_rewritten_location_even_if_the_entry_already_matches() {
    let (s, backend) = history_fixture();
    let mut rt = rune::Runtime::new(
        s,
        |_, _| rune::el(),
        (800.0, 600.0),
        rune::Env::new(true, 1.0),
    );
    rt.update(|s, tx| {
        let (flight, result) =
            start_history(s, tx, &backend, "back", json!({"back":6,"current":7}));
        let url = "https://same.test/step#section";
        s.preview.platform.history_for_test = Some(json!({"current":6,"forward":7,"url":url}));
        let pending = confirm(s, flight).expect("old address");
        s.preview
            .platform
            .document_mut()
            .observe(&WebViewEvent::SourceChanged(
                "https://same.test/step#intermediate".into(),
            ));
        let pending = confirm(s, pending).expect("intermediate address");
        s.preview
            .platform
            .document_mut()
            .observe(&WebViewEvent::SourceChanged(url.into()));
        assert!(confirm(s, pending).is_none());
        assert_eq!(result.try_recv().unwrap().unwrap()["url"], url);
    });
}

#[test]
fn same_url_history_crosses_the_middle_in_both_directions() {
    let (s, backend) = history_fixture();
    let url = "https://same.test/step";
    let target = s.preview.platform.document().witness();
    let mut rt = rune::Runtime::new(
        s,
        |_, _| rune::el(),
        (800.0, 600.0),
        rune::Env::new(true, 1.0),
    );
    let second = json!({"back":4,"current":6,"forward":7,"url":url});
    let third = json!({"back":6,"current":7,"forward":8,"url":url});
    rt.update(|s, tx| {
        for (action, from, to, wrong) in [
            ("back", &third, &second, json!({"back":7,"current":8})),
            ("forward", &second, &third, json!({"current":4,"forward":6})),
        ] {
            let (mut pending, result) = start_history(s, tx, &backend, action, from.clone());
            let mut replaced = to.clone();
            replaced["current"] = json!(9);
            for position in [from.clone(), wrong, replaced] {
                s.preview.platform.history_for_test = Some(position);
                s.preview
                    .platform
                    .document_mut()
                    .observe(&WebViewEvent::HistoryChanged {
                        can_go_back: true,
                        can_go_forward: true,
                    });
                pending = confirm(s, pending).expect("duplicate, opposite or replacement entry");
            }
            // WKWebView may have no URL or history-flag change to report.
            s.preview.platform.history_for_test = Some(to.clone());
            assert!(
                confirm(s, pending).is_none(),
                "{action} still pending at its native neighbour"
            );
            let response = result.try_recv().unwrap().unwrap();
            assert_eq!(response["url"], url);
            assert_eq!(response["target"], target);
        }
        let (mut expired, result) = start_history(s, tx, &backend, "back", third.clone());
        expired.request.expires = Instant::now();
        s.preview.platform.history_for_test = Some(second.clone());
        assert!(confirm(s, expired).is_none());
        assert!(result.try_recv().unwrap().is_err());

        let (retired, result) = start_history(s, tx, &backend, "back", third);
        s.preview.platform.history_for_test = Some(second);
        s.preview.platform.document_mut().registration = "other-view".into();
        assert!(confirm(s, retired).is_none());
        assert!(result.try_recv().unwrap().is_err());
    });
}

#[test]
fn same_url_history_confirms_back() {
    check_history_confirmation("back", true, false);
    check_history_confirmation("back", true, true);
}

#[test]
fn same_url_history_confirms_forward() {
    check_history_confirmation("forward", false, true);
    check_history_confirmation("forward", true, true);
}

fn check_history_confirmation(action: &str, can_go_back: bool, can_go_forward: bool) {
    let (mut s, backend) = history_fixture();
    let back = action == "back";
    let doc = s.preview.platform.document_mut();
    let url = doc.url.clone();
    let initial = WebViewEvent::HistoryChanged {
        can_go_back,
        can_go_forward,
    };
    doc.observe(&initial);
    let witness = doc.witness();
    let mut rt = rune::Runtime::new(
        s,
        |_, _| rune::el(),
        (800.0, 600.0),
        rune::Env::new(true, 1.0),
    );
    rt.update(|s, tx| {
        let from = json!({"back":can_go_back.then_some(1),"current":2,"forward":can_go_forward.then_some(3)});
        let (pending, result) = start_history(s, tx, &backend, action, from);
        s.preview.platform.document_mut().observe(&initial);
        let mut pending = confirm(s, pending).expect("unchanged position");
        if can_go_back && can_go_forward {
            let doc = s.preview.platform.document_mut();
            doc.observe(&WebViewEvent::HistoryChanged {
                can_go_back: back,
                can_go_forward: !back,
            });
            pending = confirm(s, pending).expect("opposite direction");
            let doc = s.preview.platform.document_mut();
            doc.observe(&WebViewEvent::NavigationCompleted {
                success: true,
                can_go_back: !back,
                can_go_forward: back,
            });
            pending = confirm(s, pending).expect("completion without a navigation start");
            s.preview.platform.document_mut().observe(&initial);
            pending = confirm(s, pending).expect("returned to the starting position");
        }
        // Two history entries can differ only in their pushState data.
        let doc = s.preview.platform.document_mut();
        doc.observe(&WebViewEvent::HistoryChanged {
            can_go_back: !back,
            can_go_forward: back,
        });
        s.preview.platform.history_for_test = Some(if back {
            json!({"current":1,"forward":2,"url":url})
        } else {
            json!({"back":2,"current":3,"url":url})
        });
        assert!(
            confirm(s, pending).is_none(),
            "{action} still pending after the history position changed at the same URL"
        );
        let response = result.try_recv().unwrap().unwrap();
        assert_eq!(response["url"], url);
        assert_eq!(response["target"], witness);
    });
}

#[test]
fn a_completed_back_to_an_unmapped_proxy_must_not_report_the_page_we_left() {
    let current = "http://current.preview.localhost:4999/previews/current";
    let old = "http://old.preview.localhost:4999/previews/old/a";
    let mut doc = Document::new();
    doc.site = super::super::bridge::Site::new(current, "http://localhost:3000/b", "current");
    doc.observe(&WebViewEvent::Ready);
    doc.observe(&WebViewEvent::SourceChanged(format!("{current}/b")));
    assert_eq!(doc.url, "http://localhost:3000/b");
    doc.observe(&WebViewEvent::NavigationStarting(old.into()));
    doc.observe(&WebViewEvent::SourceChanged(old.into()));
    doc.observe(&WebViewEvent::NavigationCompleted {
        success: true,
        can_go_back: false,
        can_go_forward: true,
    });
    assert!(doc.off_site);
    assert!(doc.url.is_empty());
    doc.observe(&WebViewEvent::SourceChanged(format!("{current}/b")));
    assert!(!doc.off_site);
    assert_eq!(doc.url, "http://localhost:3000/b");
}

#[test]
fn background_open_keeps_its_page_for_the_next_probe_under_cache_pressure() {
    use super::super::native_browser_views::MAX_PARKED_VIEWS;
    let (mut s, mut backend, tab) = connected_project_state();
    let mut bridge = isolated_bridge(s.wake.clone());
    for i in 0..MAX_PARKED_VIEWS {
        let id = format!("busy_{i}");
        parked_held_session(
            &mut s,
            &mut bridge,
            &tab,
            &backend,
            &id,
            "https://example.test/",
        );
    }
    backend.session = "background".into();
    let session = &backend.session;
    s.preview
        .native_browser_hold
        .seed_passive_hold_for_test(&tab, backend.clone());
    let page = PreviewKey::new(&*tab, &**session);
    let closes = parked_host_with_close_counter(&mut s, &page, "https://example.test/old");
    s.preview.sessions.get_mut(&page).unwrap().source = Some((&backend).into());
    let doc = s.preview.parked.get_mut(&page).unwrap().document_mut();
    doc.registration = "background-view".into();
    doc.ready = true;
    doc.url = "https://example.test/old".into();
    let url = "https://example.test/new";
    let (reply, _rx) = bounded(1);
    bridge
        .delivery
        .0
        .try_send(Message::Request(Request {
            method: "browser.execute".into(),
            params: json!({"sessionID":session, "command":{"action":"open","url":url}}),
            holder: (tab.clone(), backend.clone()),
            expires: Instant::now() + Duration::from_secs(30),
            cancelled: Arc::new(|| false),
            reply,
        }))
        .unwrap();
    s.preview.native_browser_bridge = Some(bridge);
    let mut rt = rune::Runtime::new(
        s,
        |_, _| rune::el(),
        (800.0, 600.0),
        rune::Env::new(true, 1.0),
    );
    rt.update(|s, tx| {
        poll(s, tx);
        assert_eq!(closes.get(), 0);
        let doc = s.preview.parked.get_mut(&page).unwrap().document_mut();
        doc.observe(&WebViewEvent::NavigationStarting(url.into()));
        doc.observe(&WebViewEvent::SourceChanged(url.into()));
        doc.observe(&WebViewEvent::NavigationCompleted {
            success: true,
            can_go_back: true,
            can_go_forward: false,
        });
        // End only the temporary flight protection; this fixture has no native window.
        let bridge = s.preview.native_browser_bridge.as_mut().unwrap();
        let work = bridge.pages.get_mut(&page).unwrap();
        assert!(work.flight.take().is_some());
        let (reply, probe) = bounded(1);
        bridge
            .delivery
            .0
            .try_send(Message::Request(Request {
                method: "browser.probe".into(),
                params: json!({"sessionID":session}),
                holder: (tab.clone(), backend.clone()),
                expires: Instant::now() + Duration::from_secs(5),
                cancelled: Arc::new(|| false),
                reply,
            }))
            .unwrap();
        super::super::native_browser_views::reap(s);
        poll(s, tx);
        let result = probe.try_recv().unwrap().unwrap();
        assert_eq!(
            result["url"],
            url,
            "probe after open: {result}, closes: {}",
            closes.get()
        );
    });
}

#[test]
fn an_open_without_address_reveals_the_page_there_else_the_last_address() {
    let (mut s, mut backend, tab) = connected_project_state();
    let last = "https://example.test/last";
    backend.session = "shown".into();
    let shown = backend.clone();
    let page = PreviewKey::new(&*tab, &*shown.session);
    parked_host_with_close_counter(&mut s, &page, last);
    let doc = s.preview.parked.get_mut(&page).unwrap().document_mut();
    doc.registration = "view".into();
    doc.navigation = 1;
    doc.ready = true;
    doc.url = last.into();
    let witness = doc.witness();
    backend.session = "closed".into();
    let closed = backend.clone();
    let gone = PreviewKey::new(&*tab, &*closed.session);
    s.preview.sessions.insert(
        gone.clone(),
        super::super::SessionPreview::new(last.to_owned(), false),
    );
    let mut rt = rune::Runtime::new(
        s,
        |_, _| rune::el(),
        (800.0, 600.0),
        rune::Env::new(true, 1.0),
    );
    rt.update(|s, tx| {
        let mut bridge = isolated_bridge(s.wake.clone());
        for (backend, page) in [(&shown, &page), (&closed, &gone)] {
            s.preview
                .native_browser_hold
                .seed_passive_hold_for_test(&tab, backend.clone());
            s.preview.sessions.get_mut(page).unwrap().source = Some(backend.into());
            let (reply, _result) = bounded(1);
            let request = Request {
                method: "browser.execute".into(),
                params: json!({"sessionID":backend.session, "command":{"action":"open"}}),
                holder: (tab.clone(), backend.clone()),
                expires: Instant::now() + Duration::from_secs(30),
                cancelled: Arc::new(|| false),
                reply,
            };
            dispatch(s, tx, &mut bridge, request);
            assert!(s.preview.shown.contains(page));
            assert_eq!(s.preview.sessions[page].target_url, last);
        }
        let flight = bridge.pages[&page].flight.as_ref().unwrap();
        assert!(flight.expected_url.is_none());
        assert_eq!(flight.first_navigation, 1);
        let doc = s.preview.parked.get_mut(&page).unwrap().document();
        assert_eq!(doc.witness(), witness);
    });
}

#[test]
fn an_open_without_address_succeeds_with_what_did_not_load() {
    let (mut s, backend) = history_fixture();
    s.preview.platform.document_mut().success = false;
    let tab = super::super::active_tab_key(&s);
    let page = PreviewKey::new(&*tab, &*backend.session);
    let (reply, result) = bounded(1);
    let doc = s.preview.platform.document();
    let flight = Navigation {
        request: Request {
            method: "browser.execute".into(),
            params: json!({"sessionID":backend.session, "command":{"action":"open"}}),
            holder: (tab, backend.clone()),
            expires: Instant::now() + Duration::from_secs(30),
            cancelled: Arc::new(|| false),
            reply,
        },
        kind: NavKind::Open,
        view: View::Main,
        page,
        registration: doc.registration.clone(),
        first_navigation: doc.navigation,
        initial_revision: doc.revision,
        traversal: None,
        expected_url: None,
    };
    assert!(confirm(&s, flight).is_none());
    assert_eq!(
        result.try_recv().unwrap().unwrap()["loadError"],
        "https://same.test/step did not load"
    );
}

#[test]
fn preview_poll_reaps_overflow_in_same_tick_when_bridge_flight_or_lease_ends() {
    let (mut s, backend, tab) = connected_project_state();
    let mut bridge = isolated_bridge(s.wake.clone());
    let mut leases = Vec::new();
    let mut closes = Vec::new();
    for i in 0..=super::super::native_browser_views::MAX_PARKED_VIEWS {
        let session = format!("ses_{i}");
        let url = format!("https://example.test/{i}");
        let (lease_id, count) =
            parked_held_session(&mut s, &mut bridge, &tab, &backend, &session, &url);
        leases.push(lease_id);
        closes.push(count);
    }
    assert_eq!(
        s.preview.parked.len(),
        super::super::native_browser_views::MAX_PARKED_VIEWS + 1
    );

    // End ses_0's lease via PageStep::End and verify preview::poll reaps ses_0 in the exact same tick.
    bridge
        .delivery
        .0
        .try_send(Message::Step(PageStep::End { lease: leases[0] }))
        .unwrap();
    s.preview.native_browser_bridge = Some(bridge);

    let mut rt = rune::Runtime::new(
        s,
        |_, _| rune::el(),
        (800.0, 600.0),
        rune::Env::new(true, 1.0),
    );
    rt.update(|s, tx| {
        assert!(
            super::super::poll(s, tx),
            "preview::poll must report change when reaping after PageStep::End"
        );
    });
    assert_eq!(
        rt.state.preview.parked.len(),
        super::super::native_browser_views::MAX_PARKED_VIEWS
    );
    assert!(
        !rt.state
            .preview
            .parked
            .contains_key(&PreviewKey::new(&*tab, "ses_0"))
    );
    assert_eq!(closes[0].get(), 1);
    for i in 1..=super::super::native_browser_views::MAX_PARKED_VIEWS {
        assert_eq!(closes[i].get(), 0);
    }

    // Now add a 5th parked view held by an expired Navigation flight and verify preview::poll reaps it in the same tick.
    let flight_page = PreviewKey::new(&*tab, "ses_flight");
    let flight_closes =
        parked_host_with_close_counter(&mut rt.state, &flight_page, "https://example.test/flight");
    let (reply_tx, _reply_rx) = bounded(1);
    rt.state
        .preview
        .native_browser_bridge
        .as_mut()
        .unwrap()
        .pages
        .insert(
            flight_page.clone(),
            Work {
                flight: Some(Navigation {
                    traversal: None,
                    request: Request {
                        method: "browser.execute".into(),
                        params: json!({ "sessionID": "ses_flight" }),
                        holder: (tab.clone(), backend.clone()),
                        expires: Instant::now() - Duration::from_secs(1),
                        cancelled: Arc::new(|| false),
                        reply: reply_tx,
                    },
                    kind: NavKind::Open,
                    view: View::Main,
                    page: flight_page.clone(),
                    registration: "reg-flight".into(),
                    first_navigation: 1,
                    initial_revision: 0,
                    expected_url: Some("https://example.test/flight".into()),
                }),
                lease: None,
            },
        );
    assert_eq!(
        rt.state.preview.parked.len(),
        super::super::native_browser_views::MAX_PARKED_VIEWS + 1
    );

    rt.update(|s, tx| {
        assert!(
            super::super::poll(s, tx),
            "preview::poll must report change when reaping after flight completion"
        );
    });
    assert_eq!(
        rt.state.preview.parked.len(),
        super::super::native_browser_views::MAX_PARKED_VIEWS
    );
    assert!(!rt.state.preview.parked.contains_key(&flight_page));
    assert_eq!(flight_closes.get(), 1);
    for i in 1..=super::super::native_browser_views::MAX_PARKED_VIEWS {
        assert_eq!(closes[i].get(), 0);
    }
}

#[test]
fn child_window_routing_never_falls_back_to_parent_and_closes_with_owner() {
    let (mut s, backend) = history_fixture();
    let mut child = PlatformHost::default();
    child.document_mut().registration = "child-reg-1".into();
    child.document_mut().ready = true;
    child.document_mut().visible = true;
    child.document_mut().url = "https://child.test/".into();
    let child_target = child.document().witness();
    s.preview.platform.popups.push(child);
    let holder = (super::super::active_tab_key(&s), backend.clone());

    let routed = route(
        &s,
        &json!({ "sessionID": backend.session, "target": child_target }),
        &holder,
    );
    assert!(matches!(
        routed,
        Ok((_, View::Popup { floating: false, ref registration }, _)) if registration == "child-reg-1"
    ));

    // Malformed target must never fall back to the owner preview.
    let malformed = route(
        &s,
        &json!({ "sessionID": backend.session, "target": "malformed-without-colon" }),
        &holder,
    );
    assert_eq!(malformed.err(), Some("Browser preview target changed"));

    // Closing the child rejects its target without parent fallback.
    assert!(s.preview.platform.close_popup("child-reg-1"));
    let missing = route(
        &s,
        &json!({ "sessionID": backend.session, "target": child_target }),
        &holder,
    );
    assert_eq!(missing.err(), Some("Browser preview target changed"));

    // Transitioning to a proxied site clears any existing child windows.
    let mut second = PlatformHost::default();
    second.document_mut().registration = "child-reg-2".into();
    let second_target = second.document().witness();
    s.preview.platform.popups.push(second);
    s.preview.platform.set_site(super::super::bridge::Site::new(
        "http://cap.preview.localhost:4999/previews/tok",
        "http://localhost:3000/",
        "tok",
    ));
    assert!(s.preview.platform.popups.is_empty());
    let proxied_child = route(
        &s,
        &json!({ "sessionID": backend.session, "target": second_target }),
        &holder,
    );
    assert_eq!(proxied_child.err(), Some("Browser preview target changed"));

    // Closing the owner clears child windows.
    s.preview.platform.set_site(None);
    let mut third = PlatformHost::default();
    third.document_mut().registration = "child-reg-3".into();
    s.preview.platform.popups.push(third);
    s.preview.platform.close();
    assert!(s.preview.platform.popups.is_empty());
}
