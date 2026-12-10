use super::{VersionMeta, update_backend};
use crate::{State, platform};
use codenomad_client::{Receiver, Sender, bounded, settings::info::metadata};
use std::time::Duration;

const STARTUP_RETRY_MS: [u64; 4] = [2_000, 4_000, 8_000, 16_000];
const REFRESH_INTERVAL_MS: u64 = 10 * 60 * 1_000;

#[derive(Default)]
pub(crate) struct Refresh {
    owner: Option<(String, Option<u64>, bool)>,
    flight: Option<(Sender<()>, Receiver<Option<VersionMeta>>)>,
    home_owner: Option<String>,
    home_flight: Option<(String, Sender<()>, Receiver<Option<VersionMeta>>)>,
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
    let multi_backend = crate::settings::multi_backend(s);
    let owner = backend.as_ref().map(|backend| {
        (
            backend.client_id.clone(),
            s.screen.launcher().map(|l| l.connection_generation),
            multi_backend,
        )
    });
    if s.version_refresh.owner != owner {
        let same_backend = s
            .version_refresh
            .owner
            .as_ref()
            .zip(owner.as_ref())
            .is_some_and(|((a_id, a_gen, _), (b_id, b_gen, _))| a_id == b_id && a_gen == b_gen);
        let direct = if same_backend {
            s.version_refresh.direct.clone()
        } else {
            None
        };
        let home_owner = s.version_refresh.home_owner.clone();
        let home_flight = s.version_refresh.home_flight.take();
        *s.version_refresh = Refresh {
            owner,
            home_owner,
            home_flight,
            direct,
            ..Refresh::default()
        };
        if let Some(backend) = backend {
            fetch(s, backend, 0);
        }
        return true;
    }
    false
}

fn poll_home_meta(s: &mut State) -> bool {
    let missing_home = s
        .screen
        .launcher()
        .and_then(super::saved_server::home_missing_version_meta)
        .cloned();
    let Some(home) = missing_home else {
        s.version_refresh.home_owner = None;
        s.version_refresh.home_flight = None;
        return false;
    };
    if s.version_refresh.home_owner.as_deref() != Some(home.client_id.as_str()) {
        let client_id = home.client_id.clone();
        let (cancel, cancelled) = bounded(1);
        let (out, rx) = bounded(1);
        let wake = s.wake.clone();
        s.version_refresh.home_owner = Some(client_id.clone());
        s.version_refresh.home_flight = Some((client_id, cancel, rx));
        platform::spawn(async move {
            let next = platform::reads::cancellable(&cancelled, async {
                metadata(&home)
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
        return true;
    }
    let received = s
        .version_refresh
        .home_flight
        .as_ref()
        .and_then(|(owner, _, rx)| match rx.try_recv() {
            Ok(meta) => Some((owner.clone(), meta)),
            Err(_) if rx.is_closed() => Some((owner.clone(), None)),
            Err(_) => None,
        });
    let Some((owner, meta)) = received else {
        return false;
    };
    s.version_refresh.home_flight = None;
    let Some(meta) = meta else {
        return false;
    };
    s.screen
        .launcher_mut()
        .is_some_and(|l| super::saved_server::set_home_version_meta(l, &owner, meta))
}

fn next_refresh_delay_ms(
    next: Option<&VersionMeta>,
    missing_meta: bool,
    retry_count: &mut usize,
) -> Option<u64> {
    match next {
        Some(next) if next.update_pending => {
            let i = *retry_count;
            *retry_count = (i + 1).min(STARTUP_RETRY_MS.len());
            Some(
                STARTUP_RETRY_MS
                    .get(i)
                    .copied()
                    .unwrap_or(REFRESH_INTERVAL_MS),
            )
        }
        Some(next) => {
            *retry_count = 0;
            (next.update_feed.is_some() || next.update.is_some()).then_some(REFRESH_INTERVAL_MS)
        }
        None if missing_meta => {
            let i = *retry_count;
            *retry_count = (i + 1).min(STARTUP_RETRY_MS.len());
            Some(
                STARTUP_RETRY_MS
                    .get(i)
                    .copied()
                    .unwrap_or(REFRESH_INTERVAL_MS),
            )
        }
        None => Some(REFRESH_INTERVAL_MS),
    }
}

pub(super) fn poll(s: &mut State) -> bool {
    let home_changed = poll_home_meta(s);
    if sync(s) {
        return true;
    }
    let Some((_, flight)) = s.version_refresh.flight.as_ref() else {
        return home_changed;
    };
    let next = match flight.try_recv() {
        Ok(next) => next,
        Err(_) if flight.is_closed() => None,
        Err(_) => return home_changed,
    };
    s.version_refresh.flight = None;
    #[cfg(not(target_arch = "wasm32"))]
    let feed_changed = s.desktop_updates.observe_feed(
        next.as_ref().and_then(|next| next.update_feed.as_deref()),
        next.is_some(),
    );
    #[cfg(target_arch = "wasm32")]
    let feed_changed = false;
    let missing_meta = match s.screen.launcher() {
        Some(l) => l.version_meta.is_none(),
        None => s.version_refresh.direct.is_none(),
    };
    let delay = next_refresh_delay_ms(
        next.as_ref(),
        missing_meta,
        &mut s.version_refresh.retry_count,
    );
    if let Some(delay) = delay
        && let Some(backend) = update_backend(s)
    {
        // The server owns release discovery. Refresh only its cached metadata.
        fetch(s, backend, delay);
    }
    let Some(next) = next else {
        return home_changed | feed_changed;
    };
    let value = match s.screen.launcher_mut() {
        Some(l) => &mut l.version_meta,
        None => &mut s.version_refresh.direct,
    };
    if value.as_ref() == Some(&next) {
        return home_changed | feed_changed;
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
    s.version_refresh.owner = Some((backend.client_id, None, crate::settings::multi_backend(s)));
    let (cancel, _cancelled) = bounded(1);
    let (send, reply) = bounded(1);
    send.try_send(value.as_ref().and_then(VersionMeta::from_json))
        .unwrap();
    s.version_refresh.flight = Some((cancel, reply));
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn multi_backend_toggle_reprobes_meta_without_clobbering_current_meta() {
    let mut s = crate::init();
    let mut launcher = super::Launcher::fixture();
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    launcher.connection = Some(backend);
    launcher.connection_generation = 1;
    let initial = VersionMeta {
        servers_usable: Some(false),
        local_request: Some(false),
        ..Default::default()
    };
    launcher.version_meta = Some(initial.clone());
    s.screen = crate::Screen::Launcher(Box::new(launcher));
    crate::settings::fixture_config_doc(
        &mut s,
        serde_json::json!({ "settings": { "multiBackend": false } }),
    );

    assert!(sync(&mut s));
    assert!(!sync(&mut s), "unchanged multi_backend must not refetch");
    assert_eq!(
        s.screen.launcher().unwrap().version_meta.as_ref(),
        Some(&initial)
    );

    crate::settings::fixture_config_doc(
        &mut s,
        serde_json::json!({ "settings": { "multiBackend": true } }),
    );
    assert!(
        sync(&mut s),
        "enabling multi_backend must re-probe /api/meta"
    );
    assert!(s.version_refresh.flight.is_some());
    assert_eq!(
        s.screen.launcher().unwrap().version_meta.as_ref(),
        Some(&initial),
        "re-probing must not clobber existing version_meta while in flight"
    );
    assert!(!sync(&mut s));

    crate::settings::fixture_config_doc(
        &mut s,
        serde_json::json!({ "settings": { "multiBackend": false } }),
    );
    assert!(
        sync(&mut s),
        "disabling multi_backend must also re-probe /api/meta"
    );
    assert_eq!(
        s.screen.launcher().unwrap().version_meta.as_ref(),
        Some(&initial)
    );
}

#[cfg(test)]
#[test]
fn missing_initial_meta_retries_with_bounded_startup_backoff_and_resets_on_success() {
    let mut retries = 0;
    assert_eq!(next_refresh_delay_ms(None, true, &mut retries), Some(2_000));
    assert_eq!(next_refresh_delay_ms(None, true, &mut retries), Some(4_000));
    assert_eq!(next_refresh_delay_ms(None, true, &mut retries), Some(8_000));
    assert_eq!(
        next_refresh_delay_ms(None, true, &mut retries),
        Some(16_000)
    );
    assert_eq!(
        next_refresh_delay_ms(None, true, &mut retries),
        Some(REFRESH_INTERVAL_MS)
    );
    assert_eq!(retries, STARTUP_RETRY_MS.len());

    let loaded = VersionMeta::fixture_local_servers();
    assert_eq!(
        next_refresh_delay_ms(Some(&loaded), false, &mut retries),
        None
    );
    assert_eq!(retries, 0);
    assert_eq!(
        next_refresh_delay_ms(None, false, &mut retries),
        Some(REFRESH_INTERVAL_MS)
    );
}
