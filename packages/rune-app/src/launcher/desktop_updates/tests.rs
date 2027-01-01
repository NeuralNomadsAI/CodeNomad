use super::{apk::poll_apk_open, *};
use crate::{State, backend::Backend, launcher::meta, shell::notifications};
use codenomad_client::bounded;
#[cfg(not(mobile))]
use rune::Tx;

fn server_alpha(s: &mut State, version: &str) {
    meta::fixture_reply(
        s,
        Some(serde_json::json!({
            "updateFeed": "alpha",
            "update": {
                "version": version,
                "url": format!("https://github.com/{}/releases/tag/v{version}", updater::DEFAULT_GITHUB_REPOSITORY),
                "channel": "alpha"
            }
        })),
    );
}

#[test]
fn a_download_checks_the_saved_feed_before_opening_a_retained_apk() {
    let mut rt = rune::Runtime::new(
        crate::init(),
        |_, _| rune::el(),
        (800.0, 600.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let mut offer = updater::fixture_offer("2.0.0-alpha.1", UpdateFeed::Alpha);
    offer.installable = None;
    offer.apk_url = Some(format!("{}/app.apk", offer.release_url));
    let (send, reply) = bounded(1);
    let (_check, fixture) = bounded(1);
    rt.update(|s, tx| {
        s.desktop_updates.offer = Some(offer.clone());
        s.desktop_updates.offer_feed_confirmed = true;
        s.desktop_updates.apk_open = Some((offer.clone(), reply));
        s.desktop_updates.fixture = Some(fixture);
        assert!(!poll_apk_open(s, tx));
        send.try_send(Ok(false)).unwrap();
        send.close();
        assert!(poll_apk_open(s, tx));
        assert!(s.desktop_updates.apk_offer(&offer.version).is_none());
        assert!(s.desktop_updates.check.is_some());
    });
    assert!(rt.take_url_requests().is_empty());
}

#[cfg(not(target_os = "android"))]
#[test]
fn manual_ios_shaped_offer_notifies_release_page_instead_of_install_or_apk() {
    let mut updates = DesktopUpdates::default();
    let mut offer = updater::fixture_offer("2.0.0", UpdateFeed::Stable);
    offer.installable = None;
    offer.apk_url = None;
    let (check, reply) = bounded(1);
    updates.check = Some(reply);
    check
        .try_send((offer.feed, true, CheckResult::Available(offer.clone())))
        .unwrap();
    updates.finish();
    assert!(updates.installable_offer(&offer.version).is_none());
    assert!(updates.apk_offer(&offer.version).is_none());
    assert_eq!(updates.mobile_offer(&offer.version), Some(&offer));
    assert_eq!(updates.offer().unwrap().url, offer.release_url);

    let mut s = crate::init();
    s.desktop_updates = Box::new(updates);
    notifications::measure_notices(&mut s, [0.0, 0.0, 1000.0, 720.0], &mut rune::Tx::default());
    desktop_notice(
        &mut s,
        DesktopNotice::Available {
            offer: &offer,
            keep_visible: false,
        },
    );
    let mut rt = rune::Runtime::new(
        s,
        |s: &State, _| {
            let mut layers = Vec::new();
            notifications::app_layers(s, &mut layers);
            rune::col().children(layers)
        },
        (1000.0, 720.0),
        rune::Env::new(false, 1.0),
    );
    crate::strings::with_locale("en", || {
        rt.frame(0.0);
        let tree = rt.accessibility_json().to_string();
        assert!(tree.contains(crate::strings::t(
            "releases.upgradeRequired.action.getUpdate"
        )));
        assert!(!tree.contains(crate::strings::t("releases.desktop.install")));
        assert!(!tree.contains(crate::strings::t("settings.info.updates.downloadApk")));
    });
}

#[cfg(not(mobile))]
#[test]
fn offline_saved_server_cannot_confirm_a_desktop_install() {
    use crate::launcher::{Launcher, saved_server, update_backend};

    for remote in [false, true] {
        let mut s = crate::init();
        let mut l = Launcher::fixture();
        if remote {
            let profile = serde_json::from_value(serde_json::json!({
                "id": "studio", "name": "Studio", "baseUrl": "https://studio.invalid"
            }))
            .unwrap();
            l.saved_server = Some(saved_server::Selection::fixture_connected(
                profile,
                Backend::unauthenticated("http://127.0.0.1:9/").unwrap(),
                "studio".into(),
            ));
            l.saved_server = l.capture_saved_server();
        }
        assert_eq!(l.saved_server.is_some(), remote);
        s.screen = crate::Screen::Launcher(Box::new(l));
        assert!(update_backend(&s).is_none());
        let feed = updater::resolve_feed(None);
        let offer = updater::fixture_offer("2.0.0", feed);
        let (send, reply) = bounded(1);
        s.desktop_updates.fixture = Some(reply);
        let mut tx = Tx::default();
        trigger_check(&mut s, &mut tx);
        send.try_send((feed, true, CheckResult::Available(offer.clone())))
            .unwrap();
        assert!(poll(&mut s, &mut tx));
        assert!(s.desktop_updates.offer().is_some());
        assert_eq!(
            s.desktop_updates
                .installable_offer(&offer.version)
                .is_some(),
            !remote,
            "remote={remote}"
        );
    }
}

#[cfg(not(mobile))]
#[test]
fn showing_a_saved_server_still_updates_this_computer() {
    use crate::launcher::{Launcher, VersionMeta, update_backend, update_offer};

    let mut s = crate::init();
    let home = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let mut l = Launcher::fixture();
    l.connection = Some(home.clone());
    l.server_id = Some("home".into());
    l.version_meta = Some(VersionMeta::fixture_local_servers());
    l.show_fixture_remote();
    s.screen = crate::Screen::Launcher(Box::new(l));
    assert_eq!(update_backend(&s).unwrap().client_id, home.client_id);

    let feed = updater::resolve_feed(None);
    let offer = updater::fixture_offer("2.0.0", feed);
    let (send, reply) = bounded(1);
    s.desktop_updates.fixture = Some(reply);
    let mut tx = Tx::default();
    trigger_check(&mut s, &mut tx);
    send.try_send((feed, true, CheckResult::Available(offer.clone())))
        .unwrap();
    assert!(poll(&mut s, &mut tx));

    // What the shown server reports concerns that server only.
    meta::fixture_reply(
        &mut s,
        Some(serde_json::json!({
            "localRequest": false,
            "updateFeed": "alpha",
            "update": { "version": "9.0.0", "url": offer.release_url, "channel": "alpha" }
        })),
    );
    assert!(meta::poll(&mut s));
    poll(&mut s, &mut tx);
    let shown = s.screen.launcher().unwrap().version_meta.as_ref().unwrap();
    assert_eq!(shown.update.as_ref().unwrap().version, "9.0.0");
    assert!(s.desktop_updates.installable_offer("2.0.0").is_some());
    assert_eq!(remote_release_url(&s, "2.0.0"), None);
    assert_eq!(update_offer(&s).unwrap().version, "2.0.0");
}

#[cfg(not(mobile))]
fn connected_check(base: &str, confirmed: bool) -> State {
    let mut s = crate::init();
    crate::settings::notification_fixture_for(
        &s,
        Backend::unauthenticated(base).unwrap(),
        serde_json::json!({"settings":{"notificationRouting":{
            "updates":{"screen":true,"history":true,"system":false}
        }}}),
    );
    let feed = updater::resolve_feed(None);
    let offer = updater::fixture_offer("2.0.0", feed);
    let (send, reply) = bounded(1);
    s.desktop_updates.fixture = Some(reply);
    let mut tx = Tx::default();
    trigger_check(&mut s, &mut tx);
    send.try_send((feed, confirmed, CheckResult::Available(offer)))
        .unwrap();
    assert!(poll(&mut s, &mut tx));
    s
}

#[cfg(not(mobile))]
#[test]
fn connected_remote_meta_cannot_reconfirm_install() {
    use serde_json::json;
    let local = "http://127.0.0.1:9/";
    for (base, metadata, allowed) in [
        (local, json!({"localRequest": true}), true),
        (local, json!({"serverVersion": "1.0.0"}), true),
        (
            "https://remote.invalid/",
            json!({"localRequest": true}),
            false,
        ),
        (local, json!({"localRequest": false}), false),
        (local, json!({"localRequest": "true"}), false),
    ] {
        let mut s = connected_check(base, false);
        assert!(s.desktop_updates.installable_offer("2.0.0").is_none());
        meta::fixture_reply(&mut s, Some(metadata.clone()));
        assert!(meta::poll(&mut s));
        poll(&mut s, &mut Tx::default());
        assert_eq!(s.desktop_updates.offer().unwrap().version, "2.0.0");
        assert_eq!(
            s.desktop_updates.installable_offer("2.0.0").is_some(),
            allowed,
            "{base} {metadata}"
        );
    }
}

#[cfg(not(mobile))]
#[test]
fn connected_remote_notification_keeps_download_action() {
    let mut s = connected_check("http://127.0.0.1:9/", true);
    let mut tx = Tx::default();
    notifications::measure_notices(&mut s, [0.0, 0.0, 1000.0, 720.0], &mut tx);
    let mut rt = rune::Runtime::new(
        s,
        |s: &State, _| {
            let mut layers = Vec::new();
            notifications::app_layers(s, &mut layers);
            rune::col().children(layers)
        },
        (1000.0, 720.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let install = crate::strings::t("releases.desktop.install");
    assert!(rt.accessibility_json().to_string().contains(install));
    rt.update(|s, tx| {
        let (send, reply) = bounded(1);
        s.desktop_updates.check = Some(reply);
        meta::fixture_reply(s, Some(serde_json::json!({"localRequest": false})));
        assert!(meta::poll(s));
        assert!(s.desktop_updates.installable_offer("2.0.0").is_none());
        let offer = s.desktop_updates.offer.clone().unwrap();
        send.try_send((offer.feed, true, CheckResult::Available(offer.clone())))
            .unwrap();
        assert!(poll(s, tx));
        assert_eq!(
            remote_release_url(s, "2.0.0"),
            Some(offer.release_url.as_str())
        );
    });
    rt.frame(0.02);
    let tree = rt.accessibility_json().to_string();
    assert!(
        !tree.contains(install),
        "remote notification still offers installation"
    );
    assert!(tree.contains(crate::strings::t(
        "releases.upgradeRequired.action.getUpdate"
    )));
}

#[test]
fn result_for_previous_backend_cannot_replace_the_current_offer() {
    let mut updates = DesktopUpdates::default();
    updates.set_source(Some("first"));
    let (check, reply) = bounded(1);
    updates.check = Some(reply);
    let old = updater::fixture_offer("2.0.0-alpha.1", UpdateFeed::Alpha);
    check
        .try_send((old.feed, true, CheckResult::Available(old)))
        .unwrap();
    updates.set_source(Some("next"));
    assert_eq!(updates.finish(), None);
    assert_eq!(updates.offer, None);
}

#[test]
fn an_unconfirmed_feed_can_announce_a_release_but_cannot_offer_installation() {
    let mut updates = DesktopUpdates::default();
    let (check, reply) = bounded(1);
    let offer = updater::fixture_offer("2.0.0-alpha.1", UpdateFeed::Alpha);
    updates.check = Some(reply);
    check
        .try_send((offer.feed, false, CheckResult::Available(offer.clone())))
        .unwrap();
    updates.finish();
    assert_eq!(updates.offer().unwrap().version, offer.version);
    assert!(updates.installable_offer(&offer.version).is_none());
}

#[test]
fn losing_feed_confirmation_preserves_the_known_offer_without_exposing_installation() {
    let mut updates = DesktopUpdates::default();
    let offer = updater::fixture_offer("2.0.0-alpha.1", UpdateFeed::Alpha);
    let (check, reply) = bounded(1);
    updates.check = Some(reply);
    check
        .try_send((offer.feed, true, CheckResult::Available(offer.clone())))
        .unwrap();
    updates.finish();
    assert!(updates.installable_offer(&offer.version).is_some());

    assert!(updates.observe_feed(None, false));
    assert_eq!(updates.offer.as_ref(), Some(&offer));
    assert!(updates.installable_offer(&offer.version).is_none());
    assert!(updates.observe_feed(Some("alpha"), true));
    assert!(updates.installable_offer(&offer.version).is_some());
}

#[test]
fn a_new_server_alpha_notifies_once_without_a_desktop_check_or_launcher() {
    let s = crate::init();
    let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    crate::settings::notification_fixture_for(&s, backend, serde_json::json!({ "settings": {} }));
    let mut rt = rune::Runtime::new(
        s,
        |_, _| rune::el(),
        (800.0, 600.0),
        rune::Env::new(false, 1.0),
    );
    rt.update(|s, tx| {
        for version in ["2.0.0-alpha.1", "2.0.0-alpha.2", "2.0.0-alpha.2"] {
            server_alpha(s, version);
            meta::poll(s);
            notifications::poll(s, tx);
            assert!(!poll(s, tx));
            assert!(s.desktop_updates.check.is_none());
        }
        let bubbles = notifications::test_update_bubbles(s);
        assert_eq!(bubbles.len(), 2);
        assert!(bubbles[0].0.contains("2.0.0-alpha.2") && bubbles[0].1);
        assert!(bubbles[1].0.contains("2.0.0-alpha.1") && bubbles[1].1);
    });
}

fn assert_system_offer_checks_on_click(manual: bool) {
    let s = crate::init();
    let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    crate::settings::notification_fixture_for(
        &s,
        backend,
        serde_json::json!({
            "settings": {
                "notificationRouting": { "updates": { "screen": false, "history": false, "system": true }}
            }
        }),
    );
    let mut rt = rune::Runtime::new(
        s,
        |_, _| rune::el(),
        (800.0, 600.0),
        rune::Env::new(false, 1.0),
    );
    rt.update(|s, tx| {
        notifications::set_focus_for_test(s, false);
        s.notifications.record();
        if manual {
            let (send, reply) = bounded(1);
            let feed = UpdateFeed::Alpha;
            s.desktop_updates.fixture = Some(reply);
            trigger_check(s, tx);
            send.try_send((
                feed,
                true,
                CheckResult::Available(updater::fixture_offer("2.0.0-alpha.1", feed)),
            ))
            .unwrap();
            assert!(poll(s, tx));
        } else {
            server_alpha(s, "2.0.0-alpha.1");
            assert!(meta::poll(s));
            notifications::poll(s, tx);
        }
        assert!(notifications::test_update_bubbles(s).is_empty());
        let id = s.notifications.recorded()[0].0;

        if manual {
            s.desktop_updates.offer = None;
        }
        let (send, reply) = bounded(1);
        s.desktop_updates.fixture = Some(reply);
        s.notifications.simulate_click(id);
        assert!(notifications::poll(s, tx));
        assert_eq!(
            notifications::test_update_bubbles(s),
            [(crate::strings::t("releases.desktop.checking"), false)]
        );
        if !manual {
            let offer = updater::fixture_offer("2.0.0-alpha.1", UpdateFeed::Alpha);
            send.try_send((offer.feed, true, CheckResult::Available(offer.clone())))
                .unwrap();
            assert!(poll(s, tx));
            let available = crate::strings::t("releases.desktop.available")
                .replace("{version}", &offer.version);
            assert_eq!(
                notifications::test_update_bubbles(s),
                [(available.as_str(), true)]
            );
            assert!(s.desktop_updates.install.is_none());
            assert!(
                s.desktop_updates
                    .installable_offer(&offer.version)
                    .is_some()
            );

            meta::fixture_reply(s, None);
            assert!(
                crate::launcher::poll(s, tx),
                "metadata failure requests a new render"
            );
            assert!(
                s.desktop_updates
                    .installable_offer(&offer.version)
                    .is_none()
            );
        }
    });
}

#[test]
fn activating_a_stale_system_install_offer_checks_again() {
    assert_system_offer_checks_on_click(true);
}

#[test]
fn activating_an_automatic_system_announcement_checks_before_offering_installation() {
    assert_system_offer_checks_on_click(false);
}
