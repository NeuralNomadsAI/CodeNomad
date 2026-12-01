use super::{VersionMeta, update_backend};
use crate::{State, platform};
use codenomad_client::{Receiver, Sender, bounded, settings::info::metadata};
use std::time::Duration;

const STARTUP_RETRY_MS: [u64; 4] = [2_000, 4_000, 8_000, 16_000];
const REFRESH_INTERVAL_MS: u64 = 10 * 60 * 1_000;

#[derive(Default)]
pub(crate) struct Refresh {
    owner: Option<(String, Option<u64>)>,
    flight: Option<(Sender<()>, Receiver<Option<VersionMeta>>)>,
    retry_count: usize,
    pub(super) direct: Option<VersionMeta>,
}

fn fetch(s: &mut State, backend: crate::backend::Backend, delay_ms: u64) {
    let (cancel, cancelled) = bounded(1);
    let (out, rx) = bounded(1);
    let wake = s.wake.clone();
    s.version_refresh.flight = Some((cancel, rx));
    platform::spawn(async move {
        let next = platform::reads::cancellable(&cancelled, async {
            if delay_ms != 0 {
                platform::sleep(Duration::from_millis(delay_ms)).await;
            }
            metadata(&backend)
                .await
                .ok()
                .and_then(|value| VersionMeta::from_json(&value))
        })
        .await;
        if let Some(next) = next
            && out.try_send(next).is_ok()
        {
            wake();
        }
    });
}

pub(super) fn sync(s: &mut State) -> bool {
    let backend = update_backend(s).filter(|_| {
        s.screen
            .launcher()
            .is_none_or(|l| l.connection_generation != 0)
    });
    let owner = backend.as_ref().map(|backend| {
        (
            backend.client_id.clone(),
            s.screen.launcher().map(|l| l.connection_generation),
        )
    });
    if s.version_refresh.owner != owner {
        *s.version_refresh = Refresh {
            owner,
            ..Refresh::default()
        };
        if let Some(backend) = backend {
            fetch(s, backend, 0);
        }
        return true;
    }
    false
}

pub(super) fn poll(s: &mut State) -> bool {
    if sync(s) {
        return true;
    }
    let Some((_, flight)) = s.version_refresh.flight.as_ref() else {
        return false;
    };
    let next = match flight.try_recv() {
        Ok(next) => next,
        Err(_) if flight.is_closed() => None,
        Err(_) => return false,
    };
    s.version_refresh.flight = None;
    #[cfg(not(target_arch = "wasm32"))]
    let feed_changed = s.desktop_updates.observe_feed(
        next.as_ref().and_then(|next| next.update_feed.as_deref()),
        next.is_some(),
    );
    #[cfg(target_arch = "wasm32")]
    let feed_changed = false;
    let delay = match &next {
        Some(next) if next.update_pending => {
            let i = s.version_refresh.retry_count;
            s.version_refresh.retry_count = (i + 1).min(STARTUP_RETRY_MS.len());
            Some(
                STARTUP_RETRY_MS
                    .get(i)
                    .copied()
                    .unwrap_or(REFRESH_INTERVAL_MS),
            )
        }
        Some(next) => {
            s.version_refresh.retry_count = 0;
            (next.update_feed.is_some() || next.update.is_some()).then_some(REFRESH_INTERVAL_MS)
        }
        None => Some(REFRESH_INTERVAL_MS),
    };
    if let Some(delay) = delay
        && let Some(backend) = update_backend(s)
    {
        // The server owns release discovery. Refresh only its cached metadata.
        fetch(s, backend, delay);
    }
    let Some(next) = next else {
        return feed_changed;
    };
    let value = match s.screen.launcher_mut() {
        Some(l) => &mut l.version_meta,
        None => &mut s.version_refresh.direct,
    };
    if value.as_ref() == Some(&next) {
        return feed_changed;
    }
    *value = Some(next);
    true
}

#[cfg(test)]
pub(super) fn flight_generation(s: &State) -> Option<u64> {
    s.version_refresh.flight.as_ref()?;
    s.version_refresh.owner.as_ref()?.1
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(super) fn fixture_reply(s: &mut State, value: Option<serde_json::Value>) {
    let backend = update_backend(s).unwrap();
    s.version_refresh.owner = Some((backend.client_id, None));
    let (cancel, _cancelled) = bounded(1);
    let (send, reply) = bounded(1);
    send.try_send(value.as_ref().and_then(VersionMeta::from_json))
        .unwrap();
    s.version_refresh.flight = Some((cancel, reply));
}
