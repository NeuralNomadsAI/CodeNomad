use super::super::{update_backend, version::update_meta};
use super::{
    DesktopNotice, apk::poll_apk_open, check::begin_check, desktop_notice, install_allowed,
    trigger_check,
};
use crate::{
    State,
    platform::updater::{self, CheckResult, InstallProgress},
};
use codenomad_client::TryRecvError;
use rune::Tx;
use std::time::{Duration, Instant};

const APK_REFRESH: Duration = Duration::from_secs(10 * 60);
const APK_RETRY: Duration = Duration::from_secs(60);

fn mobile_auto_check_enabled() -> bool {
    cfg!(target_os = "ios")
        || (cfg!(target_os = "android") && updater::supported_for_current_install())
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
    let previous_mobile = if cfg!(mobile) {
        s.desktop_updates
            .offer
            .as_ref()
            .and_then(|offer| s.desktop_updates.mobile_offer(&offer.version).cloned())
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
    if mobile_auto_check_enabled()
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
        && previous_mobile.as_ref() != Some(offer)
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
                Err(TryRecvError::Empty) => break false,
                Err(TryRecvError::Closed) => break true,
            };
            notice = match progress {
                InstallProgress::Downloading => continue,
                // Android installs after this and reports back only a failure; success ends the
                // process, so the install stays under way.
                InstallProgress::Restarting if cfg!(target_os = "android") => {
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
    let mobile_due = cfg!(all(mobile, not(test)))
        && mobile_auto_check_enabled()
        && updates.apk_refresh.is_none_or(|due| Instant::now() >= due)
        && !rune_theme_codenomad::shell::is_headless();
    if updates.check.is_none() && (updates.manual || mobile_due) {
        begin_check(s);
    }
    let opened = poll_apk_open(s, tx);
    let cleared = cfg!(target_os = "android")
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
