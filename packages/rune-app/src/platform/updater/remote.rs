//! A paired device asks the desktop's own updater to check or install its offer.
use super::{
    CheckResult, InstallProgress, UpdateFeed, VerifiedOffer, check_async, current_app_version,
    install, known_offer, reported_feed, resolve_feed,
};
use crate::backend::Backend;
use serde_json::{Value, json};
use std::{sync::Arc, time::Instant};

const BUSY: &str = "update_in_progress";
const CHANGED: &str = "offer_changed";
const UNAVAILABLE: &str = "desktop_unavailable";

fn matches(offer: &VerifiedOffer, params: &Value) -> bool {
    offer.installable.is_some()
        && params["feed"] == offer.feed.as_str()
        && params["version"] == offer.version
}

async fn check(feed: UpdateFeed) -> Result<Option<VerifiedOffer>, String> {
    match check_async(Some(feed.as_str().into()), Arc::new(|| {}))
        .recv()
        .await
    {
        Ok(CheckResult::UpToDate) => Ok(None),
        Ok(CheckResult::Available(offer)) if offer.installable.is_some() => Ok(Some(offer)),
        Ok(CheckResult::Busy) => Err(BUSY.into()),
        Ok(CheckResult::Failed(reason)) => Err(reason),
        _ => Err(UNAVAILABLE.into()),
    }
}

pub(crate) async fn request<F: Future<Output = Instant> + Send>(
    backend: &Backend,
    params: &Value,
    expires: &mut Instant,
    receipt: tokio::sync::oneshot::Receiver<()>,
    downloading: impl Fn(Instant) -> F,
) -> Result<Value, String> {
    let feed = reported_feed(backend)
        .await?
        .unwrap_or_else(|| resolve_feed(None));
    if params.is_null() {
        let next = check(feed).await?.map(|offer| offer.version);
        return Ok(json!({
            "supported":true, "feed":feed.as_str(), "currentVersion":current_app_version(),
            "status":if next.is_some() {"available"} else {"up_to_date"}, "nextVersion":next
        }));
    }
    // Another window of the same installation may have handled the check.
    let offer = match known_offer(feed) {
        Some(offer) => offer,
        None => check(feed).await?.ok_or(CHANGED)?,
    };
    if Instant::now() >= *expires || !matches(&offer, params) {
        return Err(CHANGED.into());
    }
    let progress = install::start(offer, Some(backend.clone()), Arc::new(|| {}), Some(receipt))
        .ok_or(CHANGED)?;
    loop {
        match progress.recv().await {
            Ok(InstallProgress::Downloading) => {
                *expires = downloading(*expires).await;
                if Instant::now() >= *expires {
                    return Err(UNAVAILABLE.into());
                }
            }
            Ok(InstallProgress::Restarting) => {
                return Ok(json!({
                    "outcome":"installing", "from":current_app_version(), "to":params["version"], "restarting":true
                }));
            }
            Ok(InstallProgress::OfferChanged) => return Err(CHANGED.into()),
            Ok(InstallProgress::Busy) => return Err(BUSY.into()),
            Ok(InstallProgress::Failed { reason, .. }) => return Err(reason),
            Err(_) => return Err(UNAVAILABLE.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_remote_click_can_only_install_the_offer_shown() {
        let mut offer = super::super::fixture_offer("2.2.0", UpdateFeed::Stable);
        let shown = json!({"feed":"stable","version":"2.2.0"});
        assert!(matches(&offer, &shown));
        assert!(!matches(
            &offer,
            &json!({"feed":"preview","version":"2.2.0"})
        ));
        assert!(!matches(
            &offer,
            &json!({"feed":"stable","version":"2.1.9"})
        ));
        offer.installable = None;
        assert!(!matches(&offer, &shown));
    }
}
