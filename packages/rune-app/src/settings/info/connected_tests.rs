use super::*;
use crate::backend::Backend;
use rune::{Env, Runtime};
use serde_json::json;
use std::{cell::RefCell, rc::Rc};

struct Harness {
    info: Info,
    prefs: Rc<RefCell<Preferences>>,
}

fn checked(base: &str, local: Value) -> Harness {
    let mut prefs = Preferences::default();
    prefs.backend = Some(Backend::unauthenticated(base).unwrap());
    let mut info = Info {
        simulate_install: true,
        ..Info::default()
    };
    info.fixture_meta(
        &prefs,
        json!({"localRequest": local, "updateFeed": "stable"}),
    );
    let offer = platform::updater::fixture_offer("2.0.0", UpdateFeed::Stable);
    let (send, reply) = bounded(1);
    info.updater_checked_feed = Some(offer.feed);
    info.updater_check = Some(reply);
    send.try_send(CheckResult::Available(offer)).unwrap();
    let wake: Waker = std::sync::Arc::new(|| {});
    assert!(info.poll_desktop_updater(&wake, None::<fn(_) -> _>, prefs.backend.as_ref()));
    Harness {
        info,
        prefs: Rc::new(RefCell::new(prefs)),
    }
}

#[test]
fn connected_remote_info_offers_download_only() {
    for (base, local, install) in [
        ("http://127.0.0.1:9/", json!(true), true),
        ("https://remote.invalid/", json!(true), false),
        ("http://127.0.0.1:9/", json!(false), false),
        ("http://127.0.0.1:9/", json!("true"), false),
    ] {
        let mut rt = Runtime::new(
            checked(base, local.clone()),
            |s: &Harness, _| {
                s.info.view(
                    &s.prefs,
                    &mut Vec::new(),
                    |s: &mut Harness| Some(&mut s.info),
                    None,
                )
            },
            (1000.0, 1400.0),
            Env::new(false, 1.0),
        );
        rt.frame(0.0);
        let tree = rt.accessibility_json().to_string();
        assert!(tree.contains("2.0.0"));
        assert_eq!(
            tree.contains(t("settings.info.updates.download")),
            !install,
            "{base} localRequest={local}"
        );
        assert_eq!(
            tree.contains(t("releases.desktop.install")),
            install,
            "{base} localRequest={local}"
        );
    }
}

#[test]
fn connected_remote_info_rejects_pending_install() {
    let Harness { mut info, prefs } = checked("http://127.0.0.1:9/", json!(true));
    info.install_requested = true;
    info.value.as_mut().unwrap()["localRequest"] = json!(false);
    let wake: Waker = std::sync::Arc::new(|| {});
    info.poll_desktop_updater(&wake, None::<fn(_) -> _>, prefs.borrow().backend.as_ref());
    assert!(!info.install_requested && info.updater_install.is_none());
}
