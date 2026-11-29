//! Platform speech boundary: microphone capture, TTS playback, and desktop local Hex engine.
pub(crate) mod capture;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod hex;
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
#[allow(dead_code)]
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

#[cfg(all(not(target_arch = "wasm32"), not(test)))]
pub(crate) fn dictation_route() -> DictationRoute {
    use std::{
        sync::{Mutex, OnceLock},
        time::{Duration, Instant},
    };
    const CACHE_TTL: Duration = Duration::from_secs(3);
    static CACHE: OnceLock<Mutex<Option<(Instant, DictationRoute)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock()
        && let Some((checked_at, route)) = *guard
        && checked_at.elapsed() < CACHE_TTL
    {
        return route;
    }
    let route = match hex::read_selected_engine() {
        Ok(hex::DictationEngine::Api) => DictationRoute::Api,
        Ok(hex::DictationEngine::Hex) => {
            if hex::is_hex_ready() {
                DictationRoute::HexReady
            } else {
                DictationRoute::HexNotReady
            }
        }
        Err(()) => DictationRoute::PreferenceUnavailable,
    };
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((Instant::now(), route));
    }
    route
}

/// Fresh, uncached authorization check immediately before uploading dictation audio to the API.
/// Matches `useDeviceDictation.ts`'s `authorizeApi()` privacy guarantee.
#[cfg(all(not(target_arch = "wasm32"), not(test)))]
pub(crate) fn authorize_api_upload() -> bool {
    matches!(hex::read_selected_engine(), Ok(hex::DictationEngine::Api))
}

#[cfg(all(not(target_arch = "wasm32"), test))]
pub(crate) fn dictation_route() -> DictationRoute {
    // Hermetic default in unit tests so host user `%APPDATA%`/`%LOCALAPPDATA%` Hex state
    // never leaks into composer/API dictation tests.
    DictationRoute::Api
}

#[cfg(all(not(target_arch = "wasm32"), test))]
pub(crate) fn authorize_api_upload() -> bool {
    true
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn dictation_route() -> DictationRoute {
    DictationRoute::Api
}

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
