use super::super::update_backend;
use super::trigger_check;
use crate::{
    State,
    platform::updater,
    shell::notifications::{DesktopNotice, desktop_notice},
};
use codenomad_client::bounded;
use rune::Tx;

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

pub(super) fn poll_apk_open(s: &mut State, tx: &mut Tx) -> bool {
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
