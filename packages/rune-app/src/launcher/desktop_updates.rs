mod apk;
mod check;
mod poll;
#[cfg(test)]
mod tests;

pub(crate) use apk::open_apk;
pub(super) use check::install_allowed;
pub(crate) use check::{check_announced, remote_release_url, trigger_check};
pub(crate) use poll::{poll, start_install};

use super::UpdateOffer;
use crate::platform::updater::{self, CheckResult, InstallProgress, UpdateFeed, VerifiedOffer};
use codenomad_client::{Receiver, TryRecvError};
use std::time::Instant;

type Checked = (UpdateFeed, bool, CheckResult);
type FeedMatch = Result<bool, String>;

pub(crate) enum DesktopNotice<'a> {
    Checking,
    Current,
    Busy,
    Available {
        offer: &'a VerifiedOffer,
        keep_visible: bool,
    },
    Failed(String),
    Downloading,
    Restarting,
}

pub(super) fn desktop_notice(s: &mut crate::State, notice: DesktopNotice<'_>) {
    let notify = s.notifications.desktop_notice_fn();
    notify(s, notice);
}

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
            Err(TryRecvError::Closed) => (
                self.feed.unwrap_or_else(|| updater::resolve_feed(None)),
                false,
                CheckResult::Failed("check closed".into()),
            ),
            Err(TryRecvError::Empty) => return None,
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

    pub(super) fn mobile_offer(&self, version: &str) -> Option<&VerifiedOffer> {
        self.offer.as_ref().filter(|offer| {
            self.offer_feed_confirmed
                && offer.version == version
                && (!cfg!(target_os = "android") || offer.apk_url.is_some())
        })
    }

    pub(crate) fn offer(&self) -> Option<UpdateOffer> {
        let offer = self.offer.as_ref()?;
        if cfg!(mobile) {
            self.mobile_offer(&offer.version)?;
        }
        Some(UpdateOffer {
            version: offer.version.clone(),
            url: offer.download_url().to_owned(),
        })
    }
}

#[cfg(all(test, target_os = "windows"))]
pub(crate) fn fixture_check(s: &mut crate::State) -> codenomad_client::Sender<Checked> {
    let (sender, receiver) = codenomad_client::bounded(1);
    s.desktop_updates.fixture = Some(receiver);
    sender
}
