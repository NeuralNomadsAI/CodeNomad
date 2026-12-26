use super::super::{VersionMeta, update_backend, version::update_meta};
use super::{DesktopNotice, desktop_notice};
use crate::{
    State,
    backend::Backend,
    platform::updater::{self, CheckResult},
};
use codenomad_client::bounded;
use rune::Tx;

pub(in crate::launcher) fn install_allowed(
    s: &State,
    backend: Option<&Backend>,
    meta: Option<&VersionMeta>,
) -> bool {
    cfg!(mobile)
        || s.screen
            .launcher()
            .is_none_or(|l| l.saved_server.is_none() || l.home_server.is_some())
            && backend.is_none_or(|b| {
                updater::install_source_allowed(
                    &b.base,
                    b.client.relayed(),
                    meta.and_then(|m| m.local_request),
                )
            })
}

pub(super) fn begin_check(s: &mut State) {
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
