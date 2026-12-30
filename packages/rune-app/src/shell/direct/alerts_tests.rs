//! Which Direct messages alert, when alerts leave, and where a tap leads.
use super::{
    View,
    alerts::{follow, poll_taps, reconcile},
    sync::summary_from_thread,
    tests::{agent_msg, desktop_runtime, make_thread},
};
use crate::{
    State, backend::Backend, files::test_http::Http, launcher::saved_server,
    platform::notification_permission::DirectTap, settings,
    shell::notifications::set_focus_for_test,
};
use codenomad_client::{
    direct::{DirectThreadSummary, MessageKind, Sender},
    push::{PushPreferences, PushStatus},
    settings::servers::RemoteServerProfile,
};
use rune::Tx;
use serde_json::{Value, json};

const URL: &str = "http://127.0.0.1:9";

fn local() -> Backend {
    Backend::unauthenticated(URL).unwrap()
}

fn config(s: &State, allow_focused: bool) {
    let settings = json!({"locale": "en", "osNotificationsAllowWhenVisible": allow_focused});
    settings::notification_test_config(s, json!({ "settings": settings }));
}

fn state_for(backend: Backend) -> State {
    let mut s = crate::init();
    crate::gallery::shell::fixture(&mut s);
    s.screen.launcher_mut().unwrap().connection = Some(backend.clone());
    s.shell.direct.bound = Some(backend.clone());
    settings::notification_fixture_for(&s, backend, Value::Null);
    config(&s, false);
    s.notifications.record_direct();
    set_focus_for_test(&mut s, false);
    s
}

fn thread(id: &str, unread: u32, message: &str) -> DirectThreadSummary {
    let message = agent_msg(id, message, MessageKind::Update, "private", vec![], None);
    summary_from_thread(&make_thread(id, "Release", unread, vec![message]))
}

/// The server's whole list arrives.
fn listed(s: &mut State, threads: Vec<DirectThreadSummary>) {
    s.shell.direct.threads = threads;
    s.shell.direct.alerts.listed = Some(s.shell.direct.generation);
    reconcile(s);
}

fn alerts(s: &State) -> usize {
    s.notifications.recorded_direct().len()
}

fn tap(server: Option<&str>, url: &str, profile: Option<&str>) -> DirectTap {
    DirectTap {
        thread_id: "dth_a".into(),
        server_id: server.map(str::to_owned),
        server_url: Some(url.into()),
        profile_id: profile.map(str::to_owned),
        is_home: profile.is_none(),
    }
}

fn follow_taps(s: &mut State, current: Option<&Backend>) -> bool {
    poll_taps(s, current, &mut Tx::default())
}

fn opened(s: &State) -> bool {
    s.shell.direct.opened && matches!(&s.shell.direct.view, View::Thread(id) if id == "dth_a")
}

#[test]
fn what_was_there_at_first_is_never_announced() {
    let mut s = state_for(local());
    // Before the whole list is read, nothing is a baseline yet.
    s.shell.direct.threads = vec![thread("dth_a", 1, "m1")];
    reconcile(&mut s);
    let threads = vec![thread("dth_a", 1, "m1"), thread("dth_b", 2, "m2")];
    listed(&mut s, threads);
    reconcile(&mut s);
    assert_eq!(alerts(&s), 0);
}

#[test]
fn a_new_agent_message_alerts_unless_the_person_is_there() {
    let mut s = state_for(local());
    listed(&mut s, vec![thread("dth_a", 0, "m1")]);
    listed(&mut s, vec![thread("dth_a", 1, "m2")]);
    let (id, title, body, target) = s.notifications.recorded_direct()[0].clone();
    assert_eq!(
        (title.as_str(), body.as_str()),
        ("Orion", "New Direct message")
    );
    assert_eq!(target, tap(None, URL, None));

    set_focus_for_test(&mut s, true);
    listed(&mut s, vec![thread("dth_a", 2, "m3")]);
    assert_eq!(alerts(&s), 1);
    config(&s, true);
    listed(&mut s, vec![thread("dth_a", 3, "m4")]);
    assert_eq!(alerts(&s), 2);

    s.shell.direct.opened = true;
    s.shell.direct.view = View::Thread("dth_a".into());
    listed(&mut s, vec![thread("dth_a", 4, "m5")]);
    assert_eq!(alerts(&s), 2);
    assert_eq!(s.notifications.removed_direct(), [id]);
}

#[test]
fn a_message_waiting_for_the_settings_alerts_once_they_are_read() {
    let mut s = state_for(local());
    listed(&mut s, vec![thread("dth_a", 0, "m1")]);
    settings::notification_test_config(&s, None);
    listed(&mut s, vec![thread("dth_a", 1, "m2")]);
    reconcile(&mut s);
    assert_eq!(alerts(&s), 0);
    assert!(s.shell.direct.alerts.pending_reconcile);
    config(&s, false);
    follow(&mut s, false);
    follow(&mut s, false);
    reconcile(&mut s);
    assert_eq!(alerts(&s), 1);
}

#[test]
fn reconnecting_repeats_nothing_and_keeps_what_arrived_meanwhile() {
    let mut s = state_for(local());
    listed(&mut s, vec![thread("dth_a", 0, "m1")]);
    listed(&mut s, vec![thread("dth_a", 1, "m2")]);
    s.shell.direct.renew_backend(Some(local()));
    reconcile(&mut s);
    listed(&mut s, vec![thread("dth_a", 1, "m2")]);
    assert_eq!(alerts(&s), 1);

    let other = Backend::unauthenticated("https://other.test").unwrap();
    s.shell.direct.reset_for_backend(Some(other));
    listed(&mut s, vec![thread("dth_a", 1, "x1")]);
    s.shell.direct.reset_for_backend(Some(local()));
    listed(&mut s, vec![thread("dth_a", 2, "m3")]);
    listed(&mut s, vec![thread("dth_a", 2, "m3")]);
    assert_eq!(alerts(&s), 2);
}

#[test]
fn a_thread_read_answered_or_gone_takes_its_alert_away() {
    let mut s = state_for(local());
    let threads = |message: &str| {
        ["dth_a", "dth_b", "dth_c"]
            .map(|id| thread(id, 1, message))
            .to_vec()
    };
    listed(&mut s, threads("m1"));
    listed(&mut s, threads("m2"));
    assert_eq!(alerts(&s), 3);
    let mut answered = thread("dth_b", 1, "m3");
    answered.last_message.as_mut().unwrap().sender = Sender::User;
    listed(&mut s, vec![thread("dth_a", 0, "m2"), answered]);
    assert_eq!(s.notifications.removed_direct().len(), 3);
}

#[test]
fn a_tap_opens_its_thread_and_leaves_mobile_settings() {
    let mut rt = desktop_runtime((600.0, 800.0));
    rt.state.workspace.as_mut().unwrap().mark_ready();
    rt.update(|s, tx| {
        settings::set_web_shown_for_test(s, true);
        let current = super::active_backend(s).unwrap();
        s.notifications.tap_direct(tap(None, URL, None));
        assert!(poll_taps(s, Some(&current), tx));
        assert!(opened(s));
        assert!(!settings::web_shown_for_test(s));
        assert!(s.shell.direct.alerts.pending_route.is_none());
    });
}

#[test]
fn a_tap_which_starts_the_app_waits_for_the_server_to_say_who_it_is() {
    let http = Http::attested("srv-a", &[]);
    let mut s = state_for(http.backend.clone());
    s.workspace = None;
    s.notifications.tap_direct(tap(Some("srv-a"), URL, None));
    assert!(!follow_taps(&mut s, None));
    let unproven = Backend::unauthenticated(&http.backend.base).unwrap();
    assert!(!follow_taps(&mut s, Some(&unproven)));
    assert!(!s.shell.direct.opened);
    assert!(follow_taps(&mut s, Some(&http.backend)));
    assert!(opened(&s));
}

fn profile() -> RemoteServerProfile {
    serde_json::from_value(json!({"id":"studio", "name":"Studio", "baseUrl":"https://studio.test"}))
        .unwrap()
}

fn two_servers(home: &Http) -> State {
    let mut s = state_for(home.backend.clone());
    s.workspace = None;
    settings::fixture_state(&mut s, json!({"remoteServers": [profile()]}));
    let l = s.screen.launcher_mut().unwrap();
    l.server_id = Some("home".into());
    l.project = None;
    s
}

#[test]
fn a_tap_moves_to_its_saved_server_and_never_opens_on_another() {
    let home = Http::attested("home", &[]);
    let mut s = two_servers(&home);
    let gone = tap(Some("gone"), "https://gone.test", Some("gone"));
    s.notifications.tap_direct(gone);
    assert!(!follow_taps(&mut s, Some(&home.backend)));
    assert!(s.shell.direct.alerts.pending_route.is_none());

    let studio = tap(Some("studio-id"), "https://studio.test", Some("studio"));
    s.notifications.tap_direct(studio);
    assert!(follow_taps(&mut s, Some(&home.backend)));
    let l = s.screen.launcher().unwrap();
    assert_eq!(l.saved_server.as_ref().unwrap().profile.id, "studio");
    assert!(!follow_taps(&mut s, Some(&home.backend)));
    assert!(!s.shell.direct.opened);
    assert!(s.shell.direct.alerts.pending_route.is_some());
}

#[test]
fn a_tap_for_the_home_server_leaves_the_saved_one() {
    let home = Http::attested("home", &[]);
    let remote = Http::attested("remote", &[]);
    let mut s = two_servers(&home);
    saved_server::activate(
        s.screen.launcher_mut().unwrap(),
        Some(saved_server::Selection::fixture_connected(
            profile(),
            remote.backend.clone(),
            "remote".into(),
        )),
    );
    s.notifications.tap_direct(tap(Some("home"), URL, None));
    assert!(follow_taps(&mut s, Some(&remote.backend)));
    assert!(s.screen.launcher().unwrap().saved_server.is_none());
    assert!(!s.shell.direct.opened);
    assert!(follow_taps(&mut s, Some(&home.backend)));
    assert!(opened(&s));
}

#[test]
fn a_message_waits_for_initial_web_push_status_before_alerting() {
    let backend = local();
    let mut s = state_for(backend.clone());
    listed(&mut s, vec![thread("dth_a", 0, "m1")]);
    settings::set_web_push_direct_probe_for_test(
        &mut s,
        Some(backend.clone()),
        None,
        false,
        true,
        None,
    );
    listed(&mut s, vec![thread("dth_a", 1, "m2")]);
    reconcile(&mut s);
    assert_eq!(alerts(&s), 0);
    assert!(s.shell.direct.alerts.pending_reconcile);

    let subscribed = PushStatus {
        enabled: true,
        vapid_public_key: "BTest".into(),
        subscribed: true,
        preferences: PushPreferences::default(),
    };
    settings::set_web_push_direct_probe_for_test(
        &mut s,
        Some(backend.clone()),
        Some(subscribed),
        true,
        false,
        None,
    );
    follow(&mut s, false);
    assert_eq!(alerts(&s), 0);
    assert!(!s.shell.direct.alerts.pending_reconcile);

    settings::set_web_push_direct_probe_for_test(
        &mut s,
        Some(backend.clone()),
        None,
        false,
        true,
        None,
    );
    listed(&mut s, vec![thread("dth_a", 2, "m3")]);
    assert_eq!(alerts(&s), 0);
    assert!(s.shell.direct.alerts.pending_reconcile);

    settings::set_web_push_direct_probe_for_test(
        &mut s,
        Some(backend),
        None,
        false,
        false,
        Some("settings.notifications.push.error"),
    );
    follow(&mut s, false);
    assert_eq!(alerts(&s), 1);
    assert!(!s.shell.direct.alerts.pending_reconcile);
}

#[test]
fn an_unattested_tap_matches_urls_ignoring_case_and_default_port() {
    let studio = Backend::unauthenticated("https://studio.test").unwrap();
    let mut s = state_for(studio.clone());
    s.workspace = None;
    s.notifications.tap_direct(DirectTap {
        thread_id: "dth_a".into(),
        server_id: None,
        server_url: Some("HTTPS://Studio.Test:443/".into()),
        profile_id: None,
        is_home: true,
    });
    assert!(follow_taps(&mut s, Some(&studio)));
    assert!(opened(&s));

    let home = Http::attested("home", &[]);
    let mut s = two_servers(&home);
    s.notifications.tap_direct(DirectTap {
        thread_id: "dth_a".into(),
        server_id: None,
        server_url: Some("HTTPS://Studio.Test:443/".into()),
        profile_id: None,
        is_home: false,
    });
    assert!(follow_taps(&mut s, Some(&home.backend)));
    let l = s.screen.launcher().unwrap();
    assert_eq!(l.saved_server.as_ref().unwrap().profile.id, "studio");
    assert!(s.shell.direct.alerts.pending_route.is_some());
}
