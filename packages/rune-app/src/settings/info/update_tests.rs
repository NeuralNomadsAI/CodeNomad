use super::*;
use crate::platform::updater::VerifiedOffer;
use rune::{Env, Runtime};
use serde_json::json;
use std::{cell::RefCell, rc::Rc, sync::Arc};

const ALPHA: &str = "1.2.0-alpha-20261130-b8fd2aa1";

fn start_check(info: &mut Info, expected_feed: &str) -> Sender<CheckResult> {
    let _guard = platform::updater::lock_for_test();
    let (out, reply) = bounded(1);
    let wake: Waker = Arc::new(|| {});
    assert!(info.poll_desktop_updater(
        &wake,
        Some(|feed: Option<String>| {
            assert_eq!(feed.as_deref(), Some(expected_feed));
            reply
        }),
        None,
    ));
    assert_eq!(info.updater_status, Some(DesktopUpdateStatus::Checking));
    out
}

fn finish_check(info: &mut Info, out: Sender<CheckResult>, result: CheckResult) {
    out.try_send(result).unwrap();
    let wake: Waker = Arc::new(|| {});
    assert!(info.poll_desktop_updater(&wake, None::<fn(_) -> _>, None));
}

fn release(info: &Info) -> (Option<&str>, Option<String>, bool) {
    info.update_release(info.value.as_ref().unwrap())
}

#[test]
fn refresh_on_installed_alpha_b8fd2aa1_shows_localized_up_to_date_without_an_offer() {
    struct Harness {
        info: Info,
        prefs: Rc<RefCell<Preferences>>,
    }
    fn view(state: &Harness, _: &mut rune::Cx<Harness>) -> El {
        state.info.view(
            &state.prefs,
            &mut Vec::new(),
            |s: &mut Harness| Some(&mut s.info),
            None,
        )
    }

    let mut prefs = Preferences::default();
    prefs.backend = Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    let mut info = Info::default();
    info.fixture_meta(
        &prefs,
        json!({
            "updateFeed": "alpha", "serverVersion": ALPHA, "ui": {"version": ALPHA},
            "system": {"platform": "win32", "name": "Windows 11 Pro (10.0.26300)"},
            "update": null,
        }),
    );
    let out = start_check(&mut info, "alpha");
    finish_check(&mut info, out, CheckResult::Failed("network".into()));
    assert_eq!(release(&info).0, None);

    let state = Harness {
        info,
        prefs: Rc::new(RefCell::new(prefs)),
    };
    let mut rt = Runtime::new(state, view, (1000.0, 1400.0), Env::new(false, 1.0));
    crate::strings::with_locale("fr", || {
        rt.frame(0.0);
        let (x, y) = rt.find("info-update-refresh").expect("Actualiser");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        assert!(rt.state.info.refresh && rt.state.info.updater_trigger);

        rt.update(|state, _| {
            let out = start_check(&mut state.info, "alpha");
            assert_eq!(release(&state.info).0, None);
            finish_check(&mut state.info, out, CheckResult::UpToDate);
        });
        rt.frame(0.02);
        let current = t("releases.desktop.current");
        assert_eq!(release(&rt.state.info), (Some(current), None, false));
        let tree = rt.accessibility_json().to_string();
        assert!(tree.contains(current));
        assert!(!tree.contains(t("settings.info.updates.download")));
        assert!(tree.contains(t("settings.info.version.ui")));
        assert!(tree.contains("Windows 11 Pro (10.0.26300)"));
    });
}

#[test]
fn each_feed_keeps_only_its_own_last_successful_result() {
    let current = t("releases.desktop.current");
    let mut info = Info {
        value: Some(json!({"updateFeed": "stable"})),
        ..Info::default()
    };
    for (feed, saved) in [
        (UpdateFeed::Stable, "stable"),
        (UpdateFeed::Preview, "preview"),
        (UpdateFeed::Alpha, "alpha"),
    ] {
        info.value = Some(json!({"updateFeed": saved}));
        assert_eq!(release(&info), (None, None, false));
        let out = start_check(&mut info, saved);
        let version = "2.0.0";
        let url = "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v2.0.0";
        finish_check(
            &mut info,
            out,
            CheckResult::Available(VerifiedOffer {
                version: version.into(),
                release_url: url.into(),
                apk_url: None,
                feed,
                installable: None,
            }),
        );
        assert_eq!(release(&info), (Some(version), Some(url.into()), false));

        info.updater_trigger = true;
        let out = start_check(&mut info, saved);
        assert_eq!(release(&info).0, Some(version));
        finish_check(&mut info, out, CheckResult::Failed("network".into()));
        assert_eq!(release(&info), (Some(version), Some(url.into()), false));

        info.updater_trigger = true;
        let out = start_check(&mut info, saved);
        finish_check(&mut info, out, CheckResult::UpToDate);
        assert_eq!(release(&info), (Some(current), None, false));

        info.updater_trigger = true;
        let out = start_check(&mut info, saved);
        finish_check(&mut info, out, CheckResult::Failed("network".into()));
        assert_eq!(release(&info), (Some(current), None, false));
        assert!(matches!(
            info.updater_status,
            Some(DesktopUpdateStatus::Failed { .. })
        ));
    }
}

#[test]
fn explicitly_unknown_feed_is_not_treated_as_the_default_feed() {
    let mut prefs = Preferences::default();
    prefs.backend = Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    let mut info = Info::default();
    info.fixture_meta(&prefs, Value::Null);
    let (cancel, _cancelled) = bounded(1);
    let (out, reply) = bounded(1);
    info.flight = Some((cancel, reply));
    out.try_send(Ok(json!({"updateFeed": "nightly"}))).unwrap();
    let wake: Waker = Arc::new(|| {});
    assert!(info.poll(&prefs, &wake));
    assert!(!info.poll_desktop_updater(&wake, Some(|_| panic!("unknown feed")), None));
    assert_eq!(release(&info), (None, None, false));
}

#[test]
fn installer_feed_change_after_an_empty_poll_clears_the_offer_and_requests_a_recheck() {
    use platform::updater::InstallProgress;

    let (out, reply) = bounded(1);
    let mut info = Info {
        value: Some(json!({"updateFeed": "alpha"})),
        updater_checked_feed: Some(UpdateFeed::Alpha),
        updater_release: Some(DesktopRelease::Available(Box::new(
            platform::updater::fixture_offer(ALPHA, UpdateFeed::Alpha),
        ))),
        updater_install: Some(reply),
        updater_status: Some(DesktopUpdateStatus::Downloading),
        ..Info::default()
    };
    let wake: Waker = Arc::new(|| {});
    assert!(!info.poll_desktop_updater(&wake, None::<fn(_) -> _>, None));
    assert_eq!(release(&info).0, Some(ALPHA));
    out.try_send(InstallProgress::OfferChanged).unwrap();
    drop(out);
    assert!(info.poll_desktop_updater(&wake, None::<fn(_) -> _>, None));
    assert_eq!(release(&info), (None, None, false));
    assert!(info.refresh && info.updater_trigger);
}

#[test]
fn a_late_check_does_not_replace_the_new_feeds_result() {
    let mut info = Info {
        value: Some(json!({"updateFeed": "alpha"})),
        ..Info::default()
    };
    let old = start_check(&mut info, "alpha");
    info.value = Some(json!({"updateFeed": "stable"}));
    finish_check(&mut info, old, CheckResult::UpToDate);
    assert_eq!(release(&info), (None, None, false));
    let new = start_check(&mut info, "stable");
    finish_check(&mut info, new, CheckResult::UpToDate);
    assert_eq!(release(&info).0, Some(t("releases.desktop.current")));
}

#[test]
fn failed_feed_confirmation_does_not_restore_the_previous_feeds_offer() {
    let mut prefs = Preferences::default();
    prefs.backend = Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    let mut info = Info::default();
    let url = "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v2.0.0";
    info.fixture_meta(
        &prefs,
        json!({"updateFeed": "alpha", "update": {
            "channel": "alpha", "version": "2.0.0", "url": url,
        }}),
    );
    assert_eq!(release(&info), (Some("2.0.0"), Some(url.into()), false));
    // The write has settled; Info is waiting for the new feed in metadata.
    info.feed_unconfirmed = true;
    let wake: Waker = Arc::new(|| {});
    for (meta, confirmed) in [
        (None, false),
        (Some(json!({})), false),
        (Some(json!({"updateFeed": "nightly"})), false),
        (Some(json!({"updateFeed": "stable"})), true),
    ] {
        let failed = meta.is_none();
        let (cancel, _cancelled) = bounded(1);
        let (out, reply) = bounded(1);
        info.flight = Some((cancel, reply));
        out.try_send(meta.ok_or("settings.info.connectivity.loadFailed"))
            .unwrap();
        assert!(info.poll(&prefs, &wake));
        assert_eq!(info.failed, failed);
        assert_eq!(info.feed_unconfirmed, !confirmed);
        assert_eq!(release(&info), (None, None, false));
    }
    let out = start_check(&mut info, "stable");
    finish_check(&mut info, out, CheckResult::UpToDate);
    assert_eq!(release(&info).0, Some(t("releases.desktop.current")));
}

#[test]
fn failed_metadata_refresh_does_not_recheck_the_cached_feed() {
    let mut prefs = Preferences::default();
    prefs.backend = Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    let mut info = Info::default();
    info.fixture_meta(&prefs, json!({"updateFeed": "alpha"}));
    let out = start_check(&mut info, "alpha");
    finish_check(&mut info, out, CheckResult::UpToDate);
    info.updater_trigger = true;
    let (cancel, _cancelled) = bounded(1);
    let (out, reply) = bounded(1);
    info.flight = Some((cancel, reply));
    let wake: Waker = Arc::new(|| {});
    assert!(!info.poll_desktop_updater(&wake, Some(|_| panic!("metadata read is pending")), None));
    out.try_send(Err("settings.info.connectivity.loadFailed"))
        .unwrap();
    assert!(info.poll(&prefs, &wake));
    assert!(!info.poll_desktop_updater(&wake, Some(|_| panic!("metadata read failed")), None));
    assert_eq!(release(&info).0, Some(t("releases.desktop.current")));
    assert!(info.updater_trigger);
}

#[test]
fn fresh_metadata_offer_is_visible_when_the_native_recheck_cannot_succeed() {
    let offer = |version, url| json!({"updateFeed": "alpha", "update": {"channel": "alpha", "version": version, "url": url}});
    let mut info = Info {
        value: Some(offer(
            "1.1.0",
            "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.1.0",
        )),
        ..Info::default()
    };
    let out = start_check(&mut info, "alpha");
    finish_check(&mut info, out, CheckResult::UpToDate);
    let up_to_date = (Some(t("releases.desktop.current")), None, false);
    assert_eq!(release(&info), up_to_date);
    info.updater_trigger = true;
    let out = start_check(&mut info, "alpha");
    finish_check(&mut info, out, CheckResult::Busy);
    assert_eq!(release(&info), up_to_date);

    let url = "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v2.0.0";
    info.value = Some(offer("2.0.0", url));
    for result in [CheckResult::Busy, CheckResult::Failed("network".into())] {
        info.updater_trigger = true;
        let out = start_check(&mut info, "alpha");
        finish_check(&mut info, out, result);
        assert_eq!(release(&info), (Some("2.0.0"), Some(url.into()), false));
    }
}

#[cfg(not(target_os = "android"))]
#[test]
fn manual_ipa_offer_shows_download_update_without_install_or_apk_labels() {
    struct Harness {
        info: Info,
        prefs: Rc<RefCell<Preferences>>,
    }
    fn view(state: &Harness, _: &mut rune::Cx<Harness>) -> El {
        state.info.view(
            &state.prefs,
            &mut Vec::new(),
            |s: &mut Harness| Some(&mut s.info),
            None,
        )
    }

    let mut prefs = Preferences::default();
    prefs.backend = Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    let mut info = Info::default();
    info.fixture_meta(&prefs, json!({"updateFeed": "stable"}));
    let url = "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/rune-v2.0.0";
    let out = start_check(&mut info, "stable");
    finish_check(
        &mut info,
        out,
        CheckResult::Available(VerifiedOffer {
            version: "2.0.0".into(),
            release_url: url.into(),
            apk_url: None,
            feed: UpdateFeed::Stable,
            installable: None,
        }),
    );
    assert_eq!(release(&info), (Some("2.0.0"), Some(url.into()), false));

    let state = Harness {
        info,
        prefs: Rc::new(RefCell::new(prefs)),
    };
    let mut rt = Runtime::new(state, view, (1000.0, 1400.0), Env::new(false, 1.0));
    crate::strings::with_locale("en", || {
        rt.frame(0.0);
        let tree = rt.accessibility_json().to_string();
        assert!(tree.contains(t("settings.info.updates.download")));
        assert!(!tree.contains(t("settings.info.updates.downloadApk")));
        assert!(!tree.contains(t("releases.desktop.install")));
    });
}

#[test]
fn busy_or_failed_recheck_keeps_the_verified_installer_in_info() {
    let mut info = Info {
        value: Some(json!({"updateFeed": "alpha"})),
        ..Info::default()
    };
    let offer = platform::updater::fixture_offer(ALPHA, UpdateFeed::Alpha);
    let check = start_check(&mut info, "alpha");
    finish_check(&mut info, check, CheckResult::Available(offer.clone()));
    for transient in [CheckResult::Busy, CheckResult::Failed("offline".into())] {
        info.updater_trigger = true;
        let check = start_check(&mut info, "alpha");
        let busy = transient == CheckResult::Busy;
        finish_check(&mut info, check, transient);
        assert!(
            matches!(&info.updater_release, Some(DesktopRelease::Available(retained)) if retained.as_ref() == &offer)
        );
        if busy {
            assert_eq!(info.updater_status, None);
        }
    }
}
