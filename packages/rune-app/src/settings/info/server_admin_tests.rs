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
    admin.server_answered();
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
    admin.server_answered();
    assert_eq!(admin.notice, None);
}
