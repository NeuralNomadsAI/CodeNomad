use super::*;

fn connected() -> (ServerAdmin, Preferences, Waker) {
    let mut prefs = Preferences::default();
    prefs.backend = Some(Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    let mut admin = ServerAdmin::default();
    let wake: Waker = std::sync::Arc::new(|| {});
    poll(&mut admin, &prefs, &wake);
    (admin, prefs, wake)
}

fn poll(admin: &mut ServerAdmin, prefs: &Preferences, wake: &Waker) {
    admin.poll(prefs, ServersSupport::Unsupported, wake, None);
}

#[test]
fn desktop_updates_follow_the_selected_computer_and_leave_local_installation_to_its_own_card() {
    let (mut admin, prefs, _) = connected();
    let mut meta = serde_json::json!({"localRequest":true, "capabilities":["desktop-update"]});
    assert_eq!(admin.update_target(&meta), None);
    meta["localRequest"] = false.into();
    assert_eq!(admin.update_target(&meta), Some(UpdateTarget::Desktop));
    meta["localRequest"] = true.into();
    assert!(
        admin
            .picker
            .preselect(&prefs, Target::Remote("studio".into()))
    );
    assert_eq!(admin.update_target(&meta), Some(UpdateTarget::Desktop));
    meta["capabilities"] = serde_json::json!([]);
    assert_eq!(admin.update_target(&meta), None);
    meta["serverSelfUpdate"] = serde_json::json!({"supported":true});
    assert_eq!(admin.update_target(&meta), Some(UpdateTarget::Server));
}

#[test]
fn an_offer_on_one_connection_never_starts_an_install_on_another() {
    let (mut admin, _, wake) = connected();
    let other = Backend::unauthenticated("http://127.0.0.1:10/").unwrap();
    admin.update_check = Some((
        UpdateTarget::Desktop,
        serde_json::from_value(serde_json::json!({
            "supported":true, "status":"available", "feed":"stable", "nextVersion":"2.2.0"
        }))
        .unwrap(),
    ));
    admin.start_apply(other, UpdateTarget::Desktop, wake);
    assert!(admin.flight.is_none());
    assert!(admin.update_check.is_some());
}

#[test]
fn a_stop_is_reported_even_when_the_connection_drops_before_its_reply() {
    let (mut admin, mut prefs, wake) = connected();
    let (out, rx) = bounded(1);
    admin.flight = Some(AdminFlight::Shutdown(rx));
    prefs.mark_transport_lost();
    poll(&mut admin, &prefs, &wake);
    out.try_send(Ok(())).unwrap();
    poll(&mut admin, &prefs, &wake);
    assert_eq!(admin.notice, Some(AdminNotice::Stopped));

    prefs.clear_transport_lost_for_test();
    poll(&mut admin, &prefs, &wake);
    assert_eq!(admin.notice, None, "a returned connection ends the notice");
}

#[test]
fn a_server_that_returns_unnoticed_ends_the_stopped_notice_once_it_answers() {
    let (mut admin, prefs, wake) = connected();
    admin.notice = Some(AdminNotice::Stopped);
    admin.metadata_finished(None);
    assert_eq!(
        admin.notice,
        Some(AdminNotice::Stopped),
        "a late answer from before the stop"
    );

    let (out, rx) = bounded(1);
    admin.restart_wait = Some(rx);
    out.try_send(()).unwrap();
    poll(&mut admin, &prefs, &wake);
    assert!(admin.take_local_refresh());
    assert_eq!(admin.notice, Some(AdminNotice::Stopped));
    admin.metadata_finished(None);
    assert_eq!(admin.notice, None);
}

#[test]
fn losing_the_connection_before_an_install_reply_still_refreshes_the_host() {
    let (mut admin, mut prefs, wake) = connected();
    let (_out, rx) = bounded(1);
    admin.flight = Some(AdminFlight::Update(rx));
    admin.notice = Some(AdminNotice::Updating);
    prefs.mark_transport_lost();
    poll(&mut admin, &prefs, &wake);
    assert!(admin.restart_wait.is_some() && admin.flight.is_none());
}

#[test]
fn a_paired_client_waits_for_new_metadata_before_checking_for_another_update() {
    let stale = serde_json::json!({"localRequest":false,"capabilities":["desktop-update"]});
    for notice in [AdminNotice::Restarting, AdminNotice::Checking] {
        let (mut admin, prefs, wake) = connected();
        admin.notice = Some(notice);
        let (out, rx) = bounded(1);
        admin.restart_wait = Some(rx);
        out.try_send(()).unwrap();
        admin.poll(&prefs, ServersSupport::Unsupported, &wake, Some(&stale));
        assert!(admin.take_local_refresh());
        assert!(admin.flight.is_none());
        admin.poll(&prefs, ServersSupport::Unsupported, &wake, Some(&stale));
        assert!(admin.flight.is_none());
        admin.metadata_finished(None);
        admin.poll(
            &prefs,
            ServersSupport::Unsupported,
            &wake,
            Some(&serde_json::json!({})),
        );
        assert!(admin.notice.is_none() && admin.flight.is_none());
    }
}

#[test]
fn restart_timeout_clears_wait_and_leaves_a_retryable_error() {
    struct Harness {
        info: super::super::Info,
        prefs: Rc<RefCell<Preferences>>,
    }
    let (admin, prefs, wake) = connected();
    let mut info = super::super::Info {
        server_admin: admin,
        ..Default::default()
    };
    info.fixture_meta(&prefs, serde_json::json!({"startId": "s1"}));
    for (key, expect_failed) in [
        ("settings.info.actions.failed", false),
        ("remoteBrowse.unreachable", true),
    ] {
        let (out, rx) = bounded(1);
        let (cancel, _) = bounded(1);
        info.flight = Some((cancel, rx));
        info.server_admin.awaiting_restart = true;
        info.server_admin.restart_start_id = Some(serde_json::json!("s1"));
        info.server_admin.notice = Some(AdminNotice::Restarting);
        info.server_admin.notice_below = true;
        assert!(info.server_admin.busy());
        out.try_send(Err(key)).unwrap();
        info.poll(&prefs, &wake);
        assert_eq!(info.failed, expect_failed);
        assert!(!info.server_admin.awaiting_restart);
        assert!(info.server_admin.restart_start_id.is_none());
        assert!(!info.server_admin.busy());
        assert_eq!(
            info.server_admin.notice,
            Some(AdminNotice::Error(t(key).into()))
        );
    }

    info.server_admin.remote_meta_failed = true;
    let prefs = Rc::new(RefCell::new(prefs));
    let mut rt = rune::Runtime::new(
        Harness { info, prefs },
        |s: &Harness, _| {
            s.info.server_admin.remote_view(
                &s.prefs.borrow(),
                &s.prefs,
                &mut Vec::new(),
                |s: &mut Harness| Some(&mut s.info),
                |s: &mut Harness| &mut s.info,
            )
        },
        (1000.0, 2000.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains(t("remoteBrowse.unreachable")));
    assert!(tree.contains(t("sessionList.loadError.retry")));
}

#[test]
fn a_folded_troubleshooting_still_says_what_became_of_the_server() {
    struct Harness {
        info: super::super::Info,
        prefs: Rc<RefCell<Preferences>>,
    }
    let (mut admin, prefs, _) = connected();
    admin.notice = Some(AdminNotice::Stopped);
    admin.notice_below = true;
    let mut info = super::super::Info {
        server_admin: admin,
        ..Default::default()
    };
    let caps = ["server-restart", "server-shutdown"];
    info.fixture_meta(
        &prefs,
        serde_json::json!({"localRequest":true, "capabilities":caps}),
    );
    let prefs = Rc::new(RefCell::new(prefs));
    let mut rt = rune::Runtime::new(
        Harness { info, prefs },
        |s: &Harness, _| {
            s.info.view(
                &s.prefs,
                &mut Vec::new(),
                |s: &mut Harness| Some(&mut s.info),
                None,
            )
        },
        (1000.0, 2000.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains(t("loadingScreen.status.stopped")));
    assert!(rt.find("info-server-restart").is_none() && rt.find("info-server-stop").is_none());

    rt.update(|s, _| s.info.server_admin.troubleshooting_open = true);
    rt.frame(0.1);
    assert!(rt.find("info-server-restart").is_some() && rt.find("info-server-stop").is_some());

    // A server that no longer reports either control.
    rt.update(|s, _| {
        s.info
            .fixture_meta(&s.prefs.borrow(), serde_json::json!({"localRequest":true}))
    });
    rt.frame(0.2);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains(t("loadingScreen.status.stopped")));
}
