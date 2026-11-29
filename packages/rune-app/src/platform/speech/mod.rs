//! Platform speech boundary: microphone capture, TTS playback, live audio, and desktop local Hex engine.
pub(crate) mod capture;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod hex;
pub(crate) mod live_audio;
pub(crate) mod playback;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod wav;

pub(crate) use capture::{
    API_MAX_PCM_BYTES, API_PCM_RATE, CaptureError, CaptureEvent, CaptureHandle, HEX_MAX_PCM_BYTES,
    HEX_PCM_RATE, RecordedAudio, microphone_available, start_capture,
};
pub(crate) use playback::{PlaybackHandle, PlaybackOutcome, play_audio, playback_available};

/// Authoritative dictation routing decision based on the desktop `choice.json` preference.
/// When `Hex` is selected (or the preference file cannot be read), dictation MUST NEVER
/// fall back to uploading audio to a cloud speech API.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DictationRoute {
    Api,
    HexReady,
    HexNotReady,
    PreferenceUnavailable,
}

#[cfg(not(target_arch = "wasm32"))]
static SHUTTING_DOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(not(target_arch = "wasm32"))]
static SHUTDOWN_SIGNAL: std::sync::OnceLock<(
    codenomad_client::Sender<()>,
    codenomad_client::Receiver<()>,
)> = std::sync::OnceLock::new();

#[cfg(not(target_arch = "wasm32"))]
fn shutdown_channel() -> &'static (codenomad_client::Sender<()>, codenomad_client::Receiver<()>) {
    SHUTDOWN_SIGNAL.get_or_init(|| codenomad_client::bounded(1))
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn is_shutting_down() -> bool {
    SHUTTING_DOWN.load(std::sync::atomic::Ordering::Acquire)
}

/// Races `task` against both per-request cancellation and desktop speech shutdown.
#[cfg(not(target_arch = "wasm32"))]
pub(super) async fn cancellable_or_shutdown<T>(
    cancelled: &codenomad_client::Receiver<()>,
    task: impl std::future::Future<Output = T>,
) -> Option<T> {
    if is_shutting_down() {
        return None;
    }
    let shutdown_rx = &shutdown_channel().1;
    let mut task = std::pin::pin!(task);
    let mut cancellation = std::pin::pin!(cancelled.recv());
    let mut shutdown = std::pin::pin!(shutdown_rx.recv());
    std::future::poll_fn(|cx| {
        if is_shutting_down()
            || cancellation.as_mut().poll(cx).is_ready()
            || shutdown.as_mut().poll(cx).is_ready()
        {
            return std::task::Poll::Ready(None);
        }
        task.as_mut().poll(cx).map(Some)
    })
    .await
}

/// Pure routing decision from an explicit `choice.json` path and Hex cache root.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn resolve_dictation_route_from(
    choice_path: &std::path::Path,
    hex_root: &std::path::Path,
) -> DictationRoute {
    match hex::preference::read_preference(choice_path) {
        Ok(hex::DictationEngine::Api) => DictationRoute::Api,
        Ok(hex::DictationEngine::Hex) => {
            if hex::manifest::discover_installation(hex_root).is_some() {
                DictationRoute::HexReady
            } else {
                DictationRoute::HexNotReady
            }
        }
        Err(()) => DictationRoute::PreferenceUnavailable,
    }
}

#[cfg(all(not(target_arch = "wasm32"), not(test)))]
fn probe_dictation_route_blocking() -> DictationRoute {
    let Some(choice_path) = hex::preference::default_preference_path() else {
        return DictationRoute::PreferenceUnavailable;
    };
    let Some(hex_root) = hex::manifest::default_hex_cache_root() else {
        return match hex::preference::read_preference(&choice_path) {
            Ok(hex::DictationEngine::Api) => DictationRoute::Api,
            Ok(hex::DictationEngine::Hex) => DictationRoute::HexNotReady,
            Err(()) => DictationRoute::PreferenceUnavailable,
        };
    };
    resolve_dictation_route_from(&choice_path, &hex_root)
}

#[cfg(all(not(target_arch = "wasm32"), not(test)))]
mod route_cache {
    use super::*;
    use std::{
        sync::{
            Mutex, OnceLock,
            atomic::{AtomicBool, Ordering},
        },
        time::{Duration, Instant},
    };

    const CACHE_TTL: Duration = Duration::from_secs(3);

    struct Entry {
        checked_at: Instant,
        route: DictationRoute,
    }

    static CACHE: OnceLock<Mutex<Option<Entry>>> = OnceLock::new();
    static REFRESHING: AtomicBool = AtomicBool::new(false);

    fn trigger_background_refresh(wake: Option<codenomad_client::Wake>) {
        if is_shutting_down() || REFRESHING.swap(true, Ordering::AcqRel) {
            return;
        }
        let _ = std::thread::Builder::new()
            .name("rune-hex-route-probe".into())
            .spawn(move || {
                let route = probe_dictation_route_blocking();
                if let Ok(mut guard) = CACHE.get_or_init(|| Mutex::new(None)).lock() {
                    *guard = Some(Entry {
                        checked_at: Instant::now(),
                        route,
                    });
                }
                REFRESHING.store(false, Ordering::Release);
                if let Some(wake) = wake {
                    wake();
                }
            });
    }

    pub(super) fn read() -> DictationRoute {
        let cache = CACHE.get_or_init(|| Mutex::new(None));
        if let Ok(guard) = cache.lock()
            && let Some(entry) = guard.as_ref()
        {
            if entry.checked_at.elapsed() >= CACHE_TTL {
                trigger_background_refresh(None);
            }
            return entry.route;
        }
        // Fail closed (`PreferenceUnavailable`) while the first off-thread probe is in flight so
        // the UI thread never blocks on synchronous filesystem I/O and never leaks audio to API.
        trigger_background_refresh(None);
        DictationRoute::PreferenceUnavailable
    }

    pub(super) fn invalidate(wake: Option<codenomad_client::Wake>) {
        if let Ok(mut guard) = CACHE.get_or_init(|| Mutex::new(None)).lock() {
            *guard = None;
        }
        trigger_background_refresh(wake);
    }

    pub(super) fn set_known(route: DictationRoute) {
        if let Ok(mut guard) = CACHE.get_or_init(|| Mutex::new(None)).lock() {
            *guard = Some(Entry {
                checked_at: Instant::now(),
                route,
            });
        }
    }
}

#[cfg(all(not(target_arch = "wasm32"), not(test)))]
pub(crate) fn dictation_route() -> DictationRoute {
    route_cache::read()
}

#[cfg(all(not(target_arch = "wasm32"), not(test)))]
pub(crate) fn invalidate_dictation_route_cache(wake: Option<codenomad_client::Wake>) {
    route_cache::invalidate(wake);
}

#[cfg(all(not(target_arch = "wasm32"), not(test)))]
pub(crate) fn update_cached_dictation_route(route: DictationRoute) {
    route_cache::set_known(route);
}

/// Fresh, uncached authorization check immediately before uploading dictation audio to the API.
/// Matches `useDeviceDictation.ts`'s `authorizeApi()` privacy guarantee.
#[cfg(all(not(target_arch = "wasm32"), not(test)))]
pub(crate) fn authorize_api_upload() -> bool {
    matches!(hex::read_selected_engine(), Ok(hex::DictationEngine::Api))
}

#[cfg(all(not(target_arch = "wasm32"), test))]
mod test_route {
    use super::*;
    use std::sync::{Mutex, MutexGuard};

    static SERIALIZE: Mutex<()> = Mutex::new(());
    static OVERRIDE: Mutex<Option<DictationRoute>> = Mutex::new(None);

    pub(crate) struct RouteOverrideGuard {
        _lock: MutexGuard<'static, ()>,
    }

    impl Drop for RouteOverrideGuard {
        fn drop(&mut self) {
            *OVERRIDE.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
    }

    pub(crate) fn override_route(route: DictationRoute) -> RouteOverrideGuard {
        let lock = SERIALIZE.lock().unwrap_or_else(|e| e.into_inner());
        *OVERRIDE.lock().unwrap_or_else(|e| e.into_inner()) = Some(route);
        RouteOverrideGuard { _lock: lock }
    }

    pub(super) fn current() -> DictationRoute {
        OVERRIDE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .unwrap_or(DictationRoute::Api)
    }
}

#[cfg(all(not(target_arch = "wasm32"), test))]
pub(crate) use test_route::override_route as mock_dictation_route;

#[cfg(all(not(target_arch = "wasm32"), test))]
pub(crate) fn dictation_route() -> DictationRoute {
    // Hermetic default (`Api`) unless explicitly overridden by a routing test so host user
    // `%APPDATA%`/`%LOCALAPPDATA%` Hex state never leaks into composer/API dictation tests.
    test_route::current()
}

#[cfg(all(not(target_arch = "wasm32"), test))]
pub(crate) fn invalidate_dictation_route_cache(_wake: Option<codenomad_client::Wake>) {}

#[cfg(all(not(target_arch = "wasm32"), test))]
pub(crate) fn update_cached_dictation_route(_route: DictationRoute) {}

#[cfg(all(not(target_arch = "wasm32"), test))]
pub(crate) fn authorize_api_upload() -> bool {
    test_route::current() == DictationRoute::Api
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn dictation_route() -> DictationRoute {
    DictationRoute::Api
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn invalidate_dictation_route_cache(_wake: Option<codenomad_client::Wake>) {}

#[cfg(target_arch = "wasm32")]
pub(crate) fn update_cached_dictation_route(_route: DictationRoute) {}

#[cfg(target_arch = "wasm32")]
pub(crate) fn authorize_api_upload() -> bool {
    true
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn shutdown() {
    SHUTTING_DOWN.store(true, std::sync::atomic::Ordering::Release);
    shutdown_channel().0.close();
    hex::stop_service();
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn resolve_dictation_route_covers_api_hex_not_ready_and_preference_unavailable() {
        let dir = std::env::temp_dir().join(format!(
            "rune-dictation-route-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let choice = dir.join("choice.json");
        let cache_root = dir.join("cache");
        fs::create_dir_all(&cache_root).unwrap();
        let rev = "01234567-89ab-4def-8123-456789abcdef";

        // Missing choice.json defaults to Api.
        assert_eq!(
            resolve_dictation_route_from(&choice, &cache_root),
            DictationRoute::Api
        );

        // Selecting Hex without an installed cache returns HexNotReady (never falls back to Api).
        fs::write(
            &choice,
            format!(r#"{{"version":1,"engine":"hex","revision":"{rev}"}}"#),
        )
        .unwrap();
        assert_eq!(
            resolve_dictation_route_from(&choice, &cache_root),
            DictationRoute::HexNotReady
        );

        // Corrupt choice.json fails closed to PreferenceUnavailable (never falls back to Api).
        fs::write(&choice, b"{corrupt").unwrap();
        assert_eq!(
            resolve_dictation_route_from(&choice, &cache_root),
            DictationRoute::PreferenceUnavailable
        );

        // Unknown engine fails closed to PreferenceUnavailable.
        fs::write(
            &choice,
            format!(r#"{{"version":1,"engine":"sapi","revision":"{rev}"}}"#),
        )
        .unwrap();
        assert_eq!(
            resolve_dictation_route_from(&choice, &cache_root),
            DictationRoute::PreferenceUnavailable
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn mock_dictation_route_gates_api_upload_authorization() {
        let _guard = mock_dictation_route(DictationRoute::HexReady);
        assert_eq!(dictation_route(), DictationRoute::HexReady);
        assert!(!authorize_api_upload());
        drop(_guard);

        let _guard2 = mock_dictation_route(DictationRoute::HexNotReady);
        assert_eq!(dictation_route(), DictationRoute::HexNotReady);
        assert!(!authorize_api_upload());
        drop(_guard2);

        let _guard3 = mock_dictation_route(DictationRoute::PreferenceUnavailable);
        assert_eq!(dictation_route(), DictationRoute::PreferenceUnavailable);
        assert!(!authorize_api_upload());
    }
}
