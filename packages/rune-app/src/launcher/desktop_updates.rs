use super::{UpdateOffer, VersionMeta, update_backend, version::update_meta};
use crate::{
    State,
    backend::Backend,
    platform::updater::{self, CheckResult, InstallProgress, UpdateFeed, VerifiedOffer},
    shell::notifications::{DesktopNotice, desktop_notice},
};
use codenomad_client::{Receiver, bounded};
use rune::Tx;
use std::time::{Duration, Instant};

type Checked = (UpdateFeed, bool, CheckResult);
type FeedMatch = Result<bool, String>;
const APK_REFRESH: Duration = Duration::from_secs(10 * 60);
const APK_RETRY: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(crate) struct DesktopUpdates {
    check: Option<Receiver<Checked>>,
    manual: bool,
    announced_url: Option<String>,
    source: Option<String>,
    feed: Option<UpdateFeed>,
    offer_feed_confirmed: bool,
    offer: Option<VerifiedOffer>,
    apk_refresh: Option<Instant>,
    apk_open: Option<(VerifiedOffer, Receiver<FeedMatch>)>,
    install: Option<Receiver<InstallProgress>>,
    restarting: Option<String>,
    #[cfg(test)]
    fixture: Option<Receiver<Checked>>,
}

impl DesktopUpdates {
    fn set_source(&mut self, source: Option<&str>) {
        if self.source.as_deref() != source {
            self.source = source.map(str::to_owned);
            self.feed = None;
            self.offer = None;
            self.offer_feed_confirmed = false;
            self.check = None;
            self.apk_refresh = None;
            self.apk_open = None;
        }
    }

    fn finish(&mut self) -> Option<Checked> {
        let result = self.check.as_ref()?;
        let (feed, confirmed, outcome) = match result.try_recv() {
            Ok(outcome) => outcome,
            Err(_) if result.is_closed() => (
                self.feed.unwrap_or_else(|| updater::resolve_feed(None)),
                false,
                CheckResult::Failed("check closed".into()),
            ),
            Err(_) => return None,
        };
        self.check = None;
        self.feed = Some(feed);
        self.offer_feed_confirmed = confirmed;
        if self.offer.as_ref().is_some_and(|offer| offer.feed != feed) {
            self.offer = None;
        }
        match &outcome {
            CheckResult::Available(offer) => self.offer = Some(offer.clone()),
            CheckResult::UpToDate => self.offer = None,
            CheckResult::Busy | CheckResult::Failed(_) => {
                if let Some(known) = updater::known_offer(feed) {
                    self.offer = Some(known);
                }
            }
        }
        Some((feed, confirmed, outcome))
    }

    pub(crate) fn installable_offer(&self, version: &str) -> Option<&VerifiedOffer> {
        self.offer.as_ref().filter(|offer| {
            self.offer_feed_confirmed && offer.version == version && offer.installable.is_some()
        })
    }

    pub(super) fn observe_feed(&mut self, saved: Option<&str>, available: bool) -> bool {
        let feed = updater::resolve_feed(saved);
        if cfg!(mobile) && available && self.feed.is_some_and(|last| last != feed) {
            self.feed = None;
            self.offer = None;
            self.offer_feed_confirmed = false;
            self.check = None;
            self.apk_refresh = None;
            self.apk_open = None;
            return true;
        }
        let Some(offer) = &self.offer else {
            return false;
        };
        let confirmed = available && feed == offer.feed;
        std::mem::replace(&mut self.offer_feed_confirmed, confirmed) != confirmed
    }

    fn apk_offer(&self, version: &str) -> Option<&VerifiedOffer> {
        self.offer.as_ref().filter(|offer| {
            self.offer_feed_confirmed && offer.version == version && offer.apk_url.is_some()
        })
    }

    pub(crate) fn offer(&self) -> Option<UpdateOffer> {
        let offer = self.offer.as_ref()?;
        if cfg!(mobile) {
            self.apk_offer(&offer.version)?;
        }
        Some(UpdateOffer {
            version: offer.version.clone(),
            url: offer.download_url().to_owned(),
        })
    }
}

pub(super) fn install_allowed(
    s: &State,
    backend: Option<&Backend>,
    meta: Option<&VersionMeta>,
) -> bool {
    cfg!(mobile)
        || s.screen.launcher().is_none_or(|l| l.saved_server.is_none())
            && backend.is_none_or(|b| {
                updater::install_source_allowed(
                    &b.base,
                    b.client.relayed(),
                    meta.and_then(|m| m.local_request),
                )
            })
}

fn begin_check(s: &mut State) {
    let backend = update_backend(s);
    let allowed = install_allowed(s, backend.as_ref(), update_meta(s));
    let updates = &mut s.desktop_updates;
    updates.set_source(backend.as_ref().map(|b| b.client_id.as_str()));
    let last = updates.feed;
    let wake = s.wake.clone();
    let start = || {
        let (out, reply) = bounded(1);
        crate::platform::spawn(async move {
            let reported = match backend {
                Some(backend) => updater::reported_feed(&backend).await,
                None => Ok(None),
            };
            if out.is_closed() {
                return;
            }
            let confirmed = allowed && reported.is_ok();
            let feed = reported
                .unwrap_or(last)
                .unwrap_or_else(|| updater::resolve_feed(None));
            let result = updater::check_async(Some(feed.as_str().into()), wake.clone());
            let result = result
                .recv()
                .await
                .unwrap_or_else(|_| CheckResult::Failed("check closed".into()));
            let _ = out.try_send((feed, confirmed, result));
            wake();
        });
        reply
    };
    #[cfg(test)]
    let result = updates.fixture.take().unwrap_or_else(start);
    #[cfg(not(test))]
    let result = start();
    updates.check = Some(result);
}

pub(crate) fn trigger_check(s: &mut State, tx: &mut Tx) {
    request_check(s, None, tx);
}

pub(crate) fn check_announced(s: &mut State, url: String, tx: &mut Tx) {
    request_check(s, Some(url), tx);
}

pub(crate) fn remote_release_url<'a>(s: &'a State, version: &str) -> Option<&'a str> {
    let offer = s.desktop_updates.offer.as_ref()?;
    let backend = update_backend(s);
    (offer.version == version
        && s.desktop_updates.source.as_deref() == backend.as_ref().map(|b| b.client_id.as_str())
        && !install_allowed(s, backend.as_ref(), update_meta(s)))
    .then_some(offer.release_url.as_str())
}

pub(crate) fn open_apk(s: &mut State, version: &str, tx: &mut Tx) {
    if s.desktop_updates.apk_open.is_some() {
        return;
    }
    let backend = update_backend(s);
    if s.desktop_updates.source.as_deref() != backend.as_ref().map(|b| b.client_id.as_str()) {
        trigger_check(s, tx);
        return;
    }
    let Some(offer) = s.desktop_updates.apk_offer(version).cloned() else {
        trigger_check(s, tx);
        return;
    };
    let Some(backend) = backend else {
        launch_apk(s, offer.download_url(), tx);
        return;
    };
    let (out, reply) = bounded(1);
    let wake = s.wake.clone();
    let feed = offer.feed;
    s.desktop_updates.apk_open = Some((offer, reply));
    crate::platform::spawn(async move {
        if out
            .try_send(updater::offer_feed_matches(feed, Some(&backend)).await)
            .is_ok()
        {
            wake();
        }
    });
}

fn launch_apk(s: &mut State, url: &str, tx: &mut Tx) {
    let failed =
        |s: &mut State| desktop_notice(s, DesktopNotice::Failed(updater::release_fallback_url()));
    if tx
        .open_url_then(url, move |s: &mut State, result, tx| {
            if result.is_err() {
                failed(s);
                tx.instant();
            }
        })
        .is_err()
    {
        failed(s);
    }
}

fn poll_apk_open(s: &mut State, tx: &mut Tx) -> bool {
    let Some((offer, reply)) = s.desktop_updates.apk_open.as_ref() else {
        return false;
    };
    let reported = match reply.try_recv() {
        Ok(reported) => reported,
        Err(_) if reply.is_closed() => Err("feed check closed".into()),
        Err(_) => return false,
    };
    let offer = offer.clone();
    s.desktop_updates.apk_open = None;
    match reported {
        Ok(true) if s.desktop_updates.apk_offer(&offer.version) == Some(&offer) => {
            launch_apk(s, offer.download_url(), tx);
        }
        Ok(_) => {
            s.desktop_updates.offer_feed_confirmed = false;
            trigger_check(s, tx);
        }
        Err(_) => desktop_notice(s, DesktopNotice::Failed(updater::release_fallback_url())),
    }
    true
}

fn request_check(s: &mut State, announced_url: Option<String>, tx: &mut Tx) {
    if s.desktop_updates.manual
        || s.desktop_updates.install.is_some()
        || s.desktop_updates.restarting.is_some()
    {
        return;
    }
    s.desktop_updates.manual = true;
    s.desktop_updates.announced_url = announced_url;
    begin_check(s);
    desktop_notice(s, DesktopNotice::Checking);
    tx.instant();
}

pub(crate) fn start_install(s: &mut State, version: &str, tx: &mut Tx) -> bool {
    let backend = update_backend(s);
    if !install_allowed(s, backend.as_ref(), update_meta(s)) || !updater::in_place_ready() {
        return false;
    }
    let Some(offer) = s.desktop_updates.installable_offer(version).cloned() else {
        return false;
    };
    if !s.desktop_updates.manual
        && s.desktop_updates.install.is_none()
        && s.desktop_updates.restarting.is_none()
    {
        let url = offer.release_url.clone();
        if s.desktop_updates.source.as_deref() != backend.as_ref().map(|b| b.client_id.as_str()) {
            trigger_check(s, tx);
            return true;
        }
        let Some(install) = updater::install_and_restart_async(offer, backend, s.wake.clone())
        else {
            trigger_check(s, tx);
            return true;
        };
        s.desktop_updates.restarting = Some(url);
        s.desktop_updates.install = Some(install);
        desktop_notice(s, DesktopNotice::Downloading);
    }
    true
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let source = update_backend(s);
    s.desktop_updates
        .set_source(source.as_ref().map(|b| b.client_id.as_str()));
    let mut notice = None;
    let mut fallback = None;
    let previous_apk = if cfg!(mobile) {
        s.desktop_updates
            .offer
            .as_ref()
            .and_then(|offer| s.desktop_updates.apk_offer(&offer.version).cloned())
    } else {
        None
    };
    let result = s.desktop_updates.finish();
    // Metadata can revoke installation while a release check is in flight.
    let revoked = s.desktop_updates.offer_feed_confirmed
        && s.desktop_updates.offer.is_some()
        && !install_allowed(s, source.as_ref(), update_meta(s));
    if revoked {
        s.desktop_updates.offer_feed_confirmed = false;
    }
    let changed = result.is_some() || revoked;
    if cfg!(mobile)
        && let Some((_, confirmed, result)) = &result
    {
        let delay =
            if *confirmed && matches!(result, CheckResult::Available(_) | CheckResult::UpToDate) {
                APK_REFRESH
            } else {
                APK_RETRY
            };
        s.desktop_updates.apk_refresh = Some(Instant::now() + delay);
        tx.wake_after(delay);
    }
    if let Some((_, _, result)) = &result
        && std::mem::take(&mut s.desktop_updates.manual)
    {
        let announced = s.desktop_updates.announced_url.take();
        notice = Some(match result {
            CheckResult::Available(offer) => DesktopNotice::Available {
                offer,
                keep_visible: announced.is_some(),
            },
            CheckResult::UpToDate => DesktopNotice::Current,
            CheckResult::Busy => DesktopNotice::Busy,
            CheckResult::Failed(reason) => {
                eprintln!("[rune-updater] {reason}");
                DesktopNotice::Failed(updater::release_fallback_url())
            }
        });
        if !matches!(result, CheckResult::Failed(_))
            && !matches!(result, CheckResult::Available(offer)
                if s.desktop_updates.installable_offer(&offer.version).is_some())
        {
            fallback = announced;
        }
    }
    if cfg!(mobile)
        && notice.is_none()
        && let Some((_, true, CheckResult::Available(offer))) = &result
        && previous_apk.as_ref() != Some(offer)
    {
        notice = Some(DesktopNotice::Available {
            offer,
            keep_visible: false,
        });
    }
    let updates = &mut s.desktop_updates;
    let mut recheck = false;
    if let Some(install) = &updates.install {
        let terminal = loop {
            let progress = match install.try_recv() {
                Ok(progress) => progress,
                Err(_) => break install.is_closed(),
            };
            notice = match progress {
                InstallProgress::Downloading => continue,
                // Android installs after this and reports back only a failure; success ends the
                // process, so the install stays under way.
                InstallProgress::Restarting if cfg!(mobile) => {
                    notice = Some(DesktopNotice::Restarting);
                    continue;
                }
                InstallProgress::Restarting => Some(DesktopNotice::Restarting),
                InstallProgress::OfferChanged => {
                    updates.restarting = None;
                    updates.offer = None;
                    recheck = true;
                    None
                }
                InstallProgress::Busy => {
                    updates.restarting = None;
                    Some(DesktopNotice::Busy)
                }
                InstallProgress::Failed {
                    release_url,
                    reason,
                } => {
                    eprintln!("[rune-updater] {reason}");
                    updates.offer_feed_confirmed = false;
                    updates.restarting = None;
                    Some(DesktopNotice::Failed(release_url))
                }
            };
            break true;
        };
        if terminal {
            updates.install = None;
        }
    }
    if updates.install.is_none()
        && !updater::has_pending_install()
        && let Some(url) = updates.restarting.take()
    {
        notice = Some(DesktopNotice::Failed(url));
    }
    if recheck {
        trigger_check(s, tx);
        return true;
    }
    let apk_due = cfg!(all(target_os = "android", not(test)))
        && updates.apk_refresh.is_none_or(|due| Instant::now() >= due)
        && !rune_theme_codenomad::shell::is_headless();
    if updates.check.is_none() && (updates.manual || apk_due) {
        begin_check(s);
    }
    let opened = poll_apk_open(s, tx);
    let cleared = cfg!(mobile)
        && !s
            .desktop_updates
            .offer
            .as_ref()
            .is_some_and(|offer| s.desktop_updates.apk_offer(&offer.version).is_some())
        && s.notifications.clear_apk_notice();
    if let Some(notice) = notice {
        desktop_notice(s, notice);
        if let Some(url) = fallback {
            let _ = tx.open_url_then(&url, |_: &mut State, _, _| {});
        }
        return true;
    }
    changed || opened || cleared
}

#[cfg(all(test, target_os = "windows"))]
pub(crate) fn fixture_check(s: &mut State) -> codenomad_client::Sender<Checked> {
    let (sender, receiver) = codenomad_client::bounded(1);
    s.desktop_updates.fixture = Some(receiver);
    sender
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::meta;
    use crate::shell::notifications;
    use codenomad_client::bounded;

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
        send.try_send(Ok(false)).unwrap();
        let (_check, fixture) = bounded(1);
        rt.update(|s, tx| {
            s.desktop_updates.offer = Some(offer.clone());
            s.desktop_updates.offer_feed_confirmed = true;
            s.desktop_updates.apk_open = Some((offer.clone(), reply));
            s.desktop_updates.fixture = Some(fixture);
            assert!(poll_apk_open(s, tx));
            assert!(s.desktop_updates.apk_offer(&offer.version).is_none());
            assert!(s.desktop_updates.check.is_some());
        });
        assert!(rt.take_url_requests().is_empty());
    }

    #[cfg(not(mobile))]
    #[test]
    fn offline_saved_server_cannot_confirm_a_desktop_install() {
        use crate::launcher::{Launcher, saved_server};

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
                l.saved_server = saved_server::capture(&l);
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
        crate::settings::notification_fixture_for(
            &s,
            backend,
            serde_json::json!({ "settings": {} }),
        );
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
}
