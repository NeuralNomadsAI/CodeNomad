//! Desktop and mobile update checks, release offer resolution, and APK feed confirmation.
use super::{Info, value_text};
use serde_json::Value;

#[cfg(mobile)]
use super::Preferences;
#[cfg(not(target_arch = "wasm32"))]
use crate::{
    platform::{
        self,
        updater::{CheckResult, VerifiedOffer, resolve_feed},
    },
    strings::t,
};
#[cfg(mobile)]
use codenomad_client::bounded;
#[cfg(not(target_arch = "wasm32"))]
use codenomad_client::{Receiver, TryRecvError};
#[cfg(not(target_arch = "wasm32"))]
use rune::Waker;

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum DesktopUpdateStatus {
    Checking,
    Downloading,
    Restarting,
    Busy,
    Failed { release_url: String },
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) enum DesktopRelease {
    UpToDate { meta_offer_version: Option<String> },
    Available(Box<VerifiedOffer>),
}

impl Info {
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn poll_desktop_updater(
        &mut self,
        wake: &Waker,
        start_check: Option<impl FnOnce(Option<String>) -> Receiver<CheckResult>>,
        backend: Option<&crate::backend::Backend>,
    ) -> bool {
        let meta = self.value.as_ref().unwrap_or(&Value::Null);
        let saved_feed = value_text(&meta["updateFeed"]);
        let same_feed = self.check_matches(meta);
        let mut changed = false;
        if let Some(rx) = &self.updater_check {
            let result = match rx.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Closed) => Some(CheckResult::Failed("check closed".into())),
                Err(TryRecvError::Empty) => None,
            };
            if let Some(result) = result {
                self.updater_check = None;
                if same_feed && !self.failed {
                    match result {
                        CheckResult::UpToDate => {
                            self.updater_release = Some(DesktopRelease::UpToDate {
                                meta_offer_version: release_offer(meta).0.map(str::to_owned),
                            });
                            self.updater_status = None;
                        }
                        CheckResult::Available(offer) => {
                            self.updater_release = Some(DesktopRelease::Available(Box::new(offer)));
                            self.updater_status = None;
                        }
                        CheckResult::Busy => {
                            self.updater_status = match &self.updater_release {
                                Some(DesktopRelease::Available(offer))
                                    if offer.installable.is_some() =>
                                {
                                    None
                                }
                                _ => Some(DesktopUpdateStatus::Busy),
                            };
                        }
                        CheckResult::Failed(_) => {
                            self.updater_status = Some(DesktopUpdateStatus::Failed {
                                release_url: platform::updater::release_fallback_url(),
                            });
                        }
                    }
                }
                changed = true;
            }
        }
        if let Some(rx) = &self.updater_install {
            loop {
                match rx.try_recv() {
                    Ok(platform::updater::InstallProgress::Downloading) => {
                        self.updater_status = Some(DesktopUpdateStatus::Downloading);
                        changed = true;
                    }
                    Ok(platform::updater::InstallProgress::Restarting) => {
                        self.updater_status = Some(DesktopUpdateStatus::Restarting);
                        changed = true;
                    }
                    Ok(platform::updater::InstallProgress::OfferChanged) => {
                        self.updater_install = None;
                        self.updater_release = None;
                        self.updater_status = None;
                        self.refresh = true;
                        self.updater_trigger = true;
                        wake();
                        return true;
                    }
                    Ok(platform::updater::InstallProgress::Busy) => {
                        self.updater_install = None;
                        self.updater_status = Some(DesktopUpdateStatus::Busy);
                        changed = true;
                        break;
                    }
                    Ok(platform::updater::InstallProgress::Failed { release_url, .. }) => {
                        self.updater_install = None;
                        self.updater_status = Some(DesktopUpdateStatus::Failed { release_url });
                        changed = true;
                        break;
                    }
                    Err(TryRecvError::Closed) => {
                        self.updater_install = None;
                        if matches!(self.updater_status, Some(DesktopUpdateStatus::Restarting))
                            && !platform::updater::has_pending_install()
                        {
                            self.updater_status = None;
                        }
                        changed = true;
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                }
            }
        }
        if std::mem::take(&mut self.install_requested)
            && self.updater_install.is_none()
            && self.updater_check.is_none()
            && self.flight.is_none()
            && !self.failed
            && same_feed
            && let Some(DesktopRelease::Available(offer)) = &self.updater_release
            && offer.installable.is_some()
            && self.install_ready(backend, meta)
        {
            #[cfg(all(test, not(mobile)))]
            assert!(!self.simulate_install, "attempted a real install in a test");
            self.updater_install = platform::updater::install_and_restart_async(
                offer.as_ref().clone(),
                backend.cloned(),
                wake.clone(),
            );
            if self.updater_install.is_some() {
                self.updater_status = Some(DesktopUpdateStatus::Downloading);
            } else {
                self.updater_release = platform::updater::known_offer(offer.feed)
                    .map(|offer| DesktopRelease::Available(Box::new(offer)));
                self.updater_trigger = true;
            }
            changed = true;
        }
        if let Some(start_check) = start_check
            && self.updater_install.is_none()
            && self.updater_check.is_none()
            && self.flight.is_none()
            && !self.failed
            && !self.feed_unconfirmed
            && self.can_check_feed(meta)
            && (std::mem::take(&mut self.updater_trigger) || !same_feed)
        {
            if !same_feed {
                self.updater_release = None;
            }
            let feed = resolve_feed(saved_feed);
            if let Some(offer) = platform::updater::known_offer(feed) {
                self.updater_release = Some(DesktopRelease::Available(Box::new(offer)));
            }
            self.updater_checked_feed = Some(feed);
            self.updater_status = Some(DesktopUpdateStatus::Checking);
            self.updater_check = Some(start_check(saved_feed.map(str::to_owned)));
            changed = true;
        }
        changed
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn install_ready(
        &self,
        backend: Option<&crate::backend::Backend>,
        meta: &Value,
    ) -> bool {
        let local = meta.get("localRequest").map(|v| v.as_bool() == Some(true));
        if backend.is_some_and(|b| {
            !platform::updater::install_source_allowed(&b.base, b.client.relayed(), local)
        }) {
            return false;
        }
        #[cfg(all(test, not(mobile)))]
        if self.simulate_install {
            return true;
        }
        platform::updater::in_place_ready()
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn can_check_feed(&self, meta: &Value) -> bool {
        meta.is_object() || cfg!(mobile) && self.owner.is_none()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn check_matches(&self, meta: &Value) -> bool {
        !self.feed_unconfirmed
            && self.can_check_feed(meta)
            && self.updater_checked_feed == Some(resolve_feed(value_text(&meta["updateFeed"])))
    }

    pub(super) fn update_release<'a>(
        &'a self,
        meta: &'a Value,
    ) -> (Option<&'a str>, Option<String>, bool) {
        if self.feed_unconfirmed {
            return (None, None, false);
        }
        let (latest, link) = release_offer(meta);
        // A successful native check supersedes metadata. If rechecking fails, show a
        // newly reported metadata offer instead of claiming the app is still current.
        #[cfg(not(target_arch = "wasm32"))]
        if self.check_matches(meta) {
            match &self.updater_release {
                Some(DesktopRelease::UpToDate { meta_offer_version })
                    if self.updater_status.is_none()
                        || latest.is_none()
                        || latest == meta_offer_version.as_deref() =>
                {
                    return (Some(t("releases.desktop.current")), None, false);
                }
                Some(DesktopRelease::Available(offer)) => {
                    return (
                        Some(&offer.version),
                        Some(offer.download_url().to_owned()),
                        offer.installable.is_some(),
                    );
                }
                _ => {}
            }
        }
        if cfg!(mobile) {
            (None, None, false)
        } else {
            (latest, link, false)
        }
    }

    #[cfg(mobile)]
    pub(super) fn check_apk_feed(&mut self, prefs: &Preferences, url: &str) -> bool {
        let Some(backend) = prefs.backend.as_ref() else {
            return false;
        };
        if self.apk_open.is_some() || prefs.update_feed_pending() {
            return true;
        }
        let Some(feed) = self.updater_checked_feed else {
            return true;
        };
        let Some(wake) = prefs
            .window_wake
            .clone()
            .or_else(|| prefs.main_wake.clone())
        else {
            return true;
        };
        let (out, reply) = bounded(1);
        self.release_open.clear();
        self.apk_open = Some((url.to_owned(), reply));
        let backend = backend.clone();
        platform::spawn(async move {
            if out
                .try_send(platform::updater::offer_feed_matches(feed, Some(&backend)).await)
                .is_ok()
            {
                wake();
            }
        });
        true
    }

    #[cfg(mobile)]
    pub(in crate::settings) fn poll_apk_open<S: 'static>(
        &mut self,
        prefs: &Preferences,
        tx: &mut rune::Tx,
        access: fn(&mut S) -> Option<&mut Info>,
    ) -> bool {
        let Some((url, reply)) = self.apk_open.as_ref() else {
            return false;
        };
        let matched = match reply.try_recv() {
            Ok(result) => result.ok(),
            Err(TryRecvError::Closed) => None,
            Err(TryRecvError::Empty) => return false,
        };
        let url = url.clone();
        self.apk_open = None;
        match matched {
            Some(true)
                if !prefs.update_feed_pending()
                    && self.current(prefs).is_some_and(|meta| {
                        self.update_release(meta).1.as_deref() == Some(url.as_str())
                    }) =>
            {
                self.release_open
                    .open(&url, tx, move |s| access(s).map(|i| &mut i.release_open));
            }
            Some(_) => {
                self.feed_unconfirmed = true;
                self.refresh = true;
                self.updater_trigger = true;
                tx.instant();
            }
            None => self.release_open.failed = true,
        }
        true
    }
}

fn release_offer(meta: &Value) -> (Option<&str>, Option<String>) {
    use codenomad_client::settings::info::release_link;
    let feed = value_text(&meta["updateFeed"]);
    // Never fall back to `support.latestServerVersion`, which tracks Tauri releases.
    // Only `/api/meta` offers marked `rune: true` (in `update` or `runeUpdate`) or legacy
    // `channel: "alpha"` target Rune when desktop `platform::updater` is absent.
    if !matches!(feed, Some("stable" | "preview" | "alpha")) {
        return (None, None);
    }
    let offer = if meta["update"]["rune"].as_bool() == Some(true)
        || value_text(&meta["update"]["channel"]) == Some("alpha")
    {
        &meta["update"]
    } else if meta["runeUpdate"]["rune"].as_bool() == Some(true) {
        &meta["runeUpdate"]
    } else {
        return (None, None);
    };
    let latest = value_text(&offer["version"]);
    let url = value_text(&offer["url"]).and_then(release_link);
    (latest, url)
}

#[test]
fn release_offer_handles_alpha_and_blocks_tauri_preview_and_support_fallback() {
    let url =
        "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.0-dev-20261129-fe2abf08";
    let tauri_preview = serde_json::json!({
        "updateFeed": "preview",
        "serverVersion": "0.1.0",
        "update": { "version": "1.2.0-dev-20261129-fe2abf08", "url": url },
        "latestRelease": { "version": "1.2.0-dev-20261129-fe2abf08", "url": url },
        "support": { "latestServerVersion": "1.2.0", "latestServerUrl": url },
    });
    assert_eq!(release_offer(&tauri_preview), (None, None));

    let alpha_url =
        "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v0.22.0-alpha-20261129-08f1a3ea";
    let alpha_offer = serde_json::json!({
        "updateFeed": "alpha",
        "serverVersion": "0.21.0",
        "update": {
            "version": "0.22.0-alpha-20261129-08f1a3ea",
            "channel": "alpha",
            "url": alpha_url
        },
        "support": { "latestServerVersion": "1.2.0", "latestServerUrl": url },
    });
    assert_eq!(
        release_offer(&alpha_offer),
        (
            Some("0.22.0-alpha-20261129-08f1a3ea"),
            Some(alpha_url.to_owned())
        )
    );

    let alpha_no_update = serde_json::json!({
        "updateFeed": "alpha",
        "serverVersion": "0.21.0",
        "update": null,
        "support": { "latestServerVersion": "1.2.0", "latestServerUrl": url },
    });
    assert_eq!(release_offer(&alpha_no_update), (None, None));

    let rune_stable_url = "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/rune-v1.2.1";
    let alpha_to_rune_stable = serde_json::json!({
        "updateFeed": "alpha",
        "serverVersion": "1.2.1-alpha-20261202-b4e646c6",
        "update": {
            "version": "1.2.1",
            "tag": "rune-v1.2.1",
            "channel": "stable",
            "rune": true,
            "url": rune_stable_url
        },
        "support": { "latestServerVersion": "1.2.1", "latestServerUrl": url },
    });
    assert_eq!(
        release_offer(&alpha_to_rune_stable),
        (Some("1.2.1"), Some(rune_stable_url.to_owned()))
    );

    let stable_rune_update = serde_json::json!({
        "updateFeed": "stable",
        "serverVersion": "1.2.0",
        "update": null,
        "runeUpdate": {
            "version": "1.2.1",
            "tag": "rune-v1.2.1",
            "channel": "stable",
            "rune": true,
            "url": rune_stable_url
        },
        "support": { "latestServerVersion": "1.3.0", "latestServerUrl": url },
    });
    assert_eq!(
        release_offer(&stable_rune_update),
        (Some("1.2.1"), Some(rune_stable_url.to_owned()))
    );

    let tauri_stable_offer = serde_json::json!({
        "updateFeed": "stable",
        "serverVersion": "1.2.0",
        "update": {
            "version": "1.2.1",
            "tag": "v1.2.1",
            "channel": "stable",
            "url": "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.1"
        },
        "support": { "latestServerVersion": "1.2.1", "latestServerUrl": url },
    });
    assert_eq!(release_offer(&tauri_stable_offer), (None, None));
}
