//! Shared update-check flight coordination, offer retention, and release verification.

use std::sync::{Mutex, OnceLock};

use codenomad_client::{Receiver, Sender, bounded};

#[cfg(not(mobile))]
use super::acquire_update_lease;
use super::{
    CheckResult, DEFAULT_GITHUB_API_BASE, InstallableUpdate, UpdateCheckOutcome, UpdateError,
    UpdateFeed, UpdaterConfig, VerifiedOffer, check_for_update, current_app_version,
    embedded_public_key, fetch_release_candidate, parse_public_key, repository, resolve_feed,
    supported_for_current_install,
};

#[derive(Default)]
pub(super) struct Checks {
    flights: Vec<CheckFlight>,
    pub(super) offers: Vec<VerifiedOffer>,
    pub(super) installing: bool,
}

struct CheckFlight {
    feed: UpdateFeed,
    cancel: Sender<()>,
    subscribers: Vec<CheckSubscriber>,
}

pub(super) struct CheckSubscriber {
    pub(super) result: Sender<CheckResult>,
    pub(super) wake: rune::Waker,
}

impl Checks {
    pub(super) fn subscribe(
        &mut self,
        feed: UpdateFeed,
        subscriber: CheckSubscriber,
    ) -> Result<Option<(Sender<()>, Receiver<()>)>, CheckSubscriber> {
        if self.installing {
            return Err(subscriber);
        }
        if let Some(flight) = self
            .flights
            .iter_mut()
            .find(|flight| flight.feed == feed && !flight.cancel.is_closed())
        {
            flight.subscribers.push(subscriber);
            return Ok(None);
        }
        let (cancel, cancelled) = bounded(1);
        self.flights.push(CheckFlight {
            feed,
            cancel: cancel.clone(),
            subscribers: vec![subscriber],
        });
        Ok(Some((cancel, cancelled)))
    }

    pub(super) fn finish(
        &mut self,
        cancel: &Sender<()>,
        outcome: CheckResult,
    ) -> (CheckResult, Vec<CheckSubscriber>) {
        let index = self
            .flights
            .iter()
            .position(|flight| flight.cancel.same_channel(cancel))
            .unwrap();
        let flight = self.flights.swap_remove(index);
        let feed = flight.feed;
        let outcome = if cancel.is_closed() {
            CheckResult::Busy
        } else {
            outcome
        };
        match &outcome {
            CheckResult::UpToDate => self.offers.retain(|offer| offer.feed != feed),
            CheckResult::Available(offer) => {
                self.offers.retain(|old| old.feed != feed);
                self.offers.push(offer.clone());
            }
            CheckResult::Busy | CheckResult::Failed(_) => {}
        }
        (outcome, flight.subscribers)
    }

    pub(super) fn reserve_install(&mut self, offer: &VerifiedOffer) -> Option<bool> {
        if !self.offers.contains(offer) {
            return None;
        }
        if self.installing {
            return Some(false);
        }
        self.installing = true;
        for flight in &self.flights {
            flight.cancel.close();
        }
        Some(true)
    }
}

pub(super) struct InstallReservation;

impl Drop for InstallReservation {
    fn drop(&mut self) {
        checks().lock().unwrap().installing = false;
    }
}

impl CheckSubscriber {
    pub(super) fn deliver(self, outcome: CheckResult) {
        let _ = self.result.try_send(outcome);
        (self.wake)();
    }
}

pub(super) fn checks() -> &'static Mutex<Checks> {
    static CHECKS: OnceLock<Mutex<Checks>> = OnceLock::new();
    CHECKS.get_or_init(|| Mutex::new(Checks::default()))
}

// Different feeds must take turns. Same-feed callers subscribe to one result.
pub(super) static CHECK_SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(crate) fn known_offer(feed: UpdateFeed) -> Option<VerifiedOffer> {
    checks()
        .lock()
        .unwrap()
        .offers
        .iter()
        .find(|offer| offer.feed == feed)
        .cloned()
}

/// Shares a non-blocking check of `latest-rune.json` among same-feed callers.
pub fn check_async(saved_feed: Option<String>, wake: rune::Waker) -> Receiver<CheckResult> {
    let (tx, rx) = bounded(1);
    let feed = resolve_feed(saved_feed.as_deref());
    let job = checks()
        .lock()
        .unwrap()
        .subscribe(feed, CheckSubscriber { result: tx, wake });
    match job {
        Ok(Some((cancel, cancelled))) => super::super::spawn(async move {
            let outcome = super::super::reads::cancellable(&cancelled, async {
                let _serial = CHECK_SERIAL.lock().await;
                run_check(
                    DEFAULT_GITHUB_API_BASE,
                    &repository(),
                    current_app_version(),
                    feed,
                )
                .await
            })
            .await
            .unwrap_or(CheckResult::Busy);
            let (outcome, subscribers) = checks().lock().unwrap().finish(&cancel, outcome);
            for subscriber in subscribers {
                subscriber.deliver(outcome.clone());
            }
        }),
        Err(subscriber) => subscriber.deliver(CheckResult::Busy),
        Ok(None) => {}
    }
    rx
}

async fn run_check(
    api_base: &str,
    repo: &str,
    current_version: &str,
    feed: UpdateFeed,
) -> CheckResult {
    #[cfg(not(mobile))]
    let Ok(_lease) = acquire_update_lease() else {
        return CheckResult::Busy;
    };
    // Only the directly distributed Android APK attaches an installer. Play Store builds use
    // store updates; iOS cannot install in place and only checks for a newer IPA.
    #[cfg(target_os = "android")]
    if !supported_for_current_install() {
        return CheckResult::UpToDate;
    }
    let result = if cfg!(target_os = "android") {
        codenomad_desktop_updater::fetch_android_release_candidate(
            api_base,
            repo,
            current_version,
            feed,
        )
        .await
    } else if cfg!(target_os = "ios") {
        codenomad_desktop_updater::fetch_ios_release_candidate(
            api_base,
            repo,
            current_version,
            feed,
        )
        .await
    } else {
        fetch_release_candidate(api_base, repo, current_version, feed).await
    };
    let discovered = match result {
        Ok(Some(release)) => release,
        Ok(None) => return CheckResult::UpToDate,
        Err(err) => return CheckResult::Failed(err.to_string()),
    };
    let offer = VerifiedOffer {
        version: discovered.candidate.version.clone(),
        release_url: discovered.release_url,
        apk_url: None,
        feed,
        installable: None,
    };
    #[cfg(target_os = "ios")]
    return CheckResult::Available(offer);
    #[cfg(not(target_os = "ios"))]
    let mut offer = offer;

    #[cfg(not(target_os = "ios"))]
    {
        let config = embedded_public_key()
            .filter(|key| parse_public_key(key).is_ok())
            .and_then(|key| {
                UpdaterConfig::new(current_version, &discovered.manifest_url, key).ok()
            });
        let Some(cfg) = config else {
            return if cfg!(target_os = "android") {
                CheckResult::Failed("Android update verification unavailable".into())
            } else {
                CheckResult::Available(offer)
            };
        };
        let cfg = cfg.with_release_candidate(&discovered.candidate);

        match check_for_update(&cfg).await {
            Ok(UpdateCheckOutcome::Available(info)) => {
                if cfg!(target_os = "android") {
                    match discovered.candidate.android_apk_urls(repo) {
                        Ok(urls) if urls.iter().any(|url| url.as_str() == info.url) => {
                            offer.apk_url = Some(info.url.clone())
                        }
                        _ => {
                            return CheckResult::Failed(
                                "Android APK does not match the selected release".into(),
                            );
                        }
                    }
                }
                offer.installable = supported_for_current_install().then_some(InstallableUpdate {
                    manifest_url: discovered.manifest_url,
                    expected_version: discovered.candidate.version,
                    preview_ordering: discovered.candidate.preview_ordering,
                    info,
                });
                CheckResult::Available(offer)
            }
            Ok(UpdateCheckOutcome::UpToDate { .. }) => CheckResult::UpToDate,
            Err(UpdateError::TargetUnavailable { .. }) if !cfg!(target_os = "android") => {
                CheckResult::Available(offer)
            }
            Err(err) => CheckResult::Failed(err.to_string()),
        }
    }
}
