//! Platform speech boundary: microphone capture, TTS playback, live audio, and desktop local Hex engine.
#[cfg(target_os = "android")]
#[allow(unsafe_code)]
#[cfg_attr(test, allow(dead_code))]
mod android;
pub(crate) mod capture;
pub(crate) mod choice;
#[cfg(any(target_os = "macos", target_os = "ios"))]
#[allow(unsafe_code)]
#[cfg_attr(test, allow(dead_code))]
mod core_audio;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod hex;
pub(crate) mod live_audio;
mod live_transcription;
pub(crate) mod playback;
pub(crate) mod recorded;
pub(crate) mod system_voice;
pub(crate) mod wav;

#[cfg(target_os = "android")]
use android as device;
#[cfg(any(target_os = "macos", target_os = "ios"))]
use core_audio as device;

pub(crate) use capture::secure_context;
pub(crate) use capture::{
    API_MAX_PCM_BYTES, API_PCM_RATE, CaptureError, CaptureEvent, CaptureHandle, HEX_MAX_PCM_BYTES,
    HEX_PCM_RATE, RecordedAudio, Tail, microphone_available, recognizer_available, start_capture,
    start_recognition, start_tailed_capture,
};
pub(crate) use live_transcription::LiveTranscription;
pub(crate) use playback::{PlaybackHandle, PlaybackOutcome, play_audio, playback_available};

#[cfg(all(unix, not(mobile)))]
fn find_binary(name: &str) -> Option<std::path::PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths)
        .map(|p| p.join(name))
        .find(|p| {
            std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

#[cfg(all(unix, not(mobile)))]
fn has_binary(name: &str) -> bool {
    find_binary(name).is_some()
}

/// The speech input the device itself offers, chosen as the `System` engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SystemDictation {
    /// Windows voice typing, which types into the focused field by itself.
    VoiceTyping,
    /// The phone's or the browser's recognizer, see [`start_recognition`].
    Recognizer,
}

/// What to say when the microphone is refused.
pub(crate) fn permission_error_key() -> &'static str {
    if cfg!(target_os = "macos") {
        "promptInput.voiceInput.error.permissionDenied"
    } else {
        "promptInput.voiceInput.error.permission"
    }
}

pub(crate) fn system_dictation() -> Option<SystemDictation> {
    #[cfg(test)]
    if let Some(engine) = SYSTEM_DICTATION.get() {
        return Some(engine);
    }
    // Tests see only the engine they mock, on every computer.
    if cfg!(all(windows, not(mobile), not(test))) {
        Some(SystemDictation::VoiceTyping)
    } else {
        recognizer_available().then_some(SystemDictation::Recognizer)
    }
}

#[cfg(test)]
std::thread_local! {
    static SYSTEM_DICTATION: std::cell::Cell<Option<SystemDictation>> = Default::default();
}

/// Resets a thread-local mock when dropped.
#[cfg(test)]
#[must_use]
pub(crate) struct MockReset(fn());

#[cfg(test)]
impl Drop for MockReset {
    fn drop(&mut self) {
        (self.0)();
    }
}

#[cfg(test)]
pub(crate) fn mock_system_dictation(engine: SystemDictation) -> MockReset {
    SYSTEM_DICTATION.set(Some(engine));
    MockReset(|| SYSTEM_DICTATION.set(None))
}

/// Asks the device about its voice and recorded recognizer, off the async workers and before a
/// view needs the answers: asking is slow.
pub(crate) async fn probe_engines() {
    #[cfg(not(target_arch = "wasm32"))]
    let _ = tokio::task::spawn_blocking(|| {
        #[cfg(target_os = "android")]
        android::probe();
        // Elsewhere the voice keeps its own answer.
        #[cfg(not(target_os = "android"))]
        system_voice::available();
    })
    .await;
}

/// Sends Windows' voice typing shortcut, see `codenomad_host_process::open_voice_typing`.
pub(crate) fn open_voice_typing() -> Option<bool> {
    #[cfg(all(windows, not(test)))]
    return codenomad_host_process::open_voice_typing();
    // Tests never send keys.
    #[cfg(not(all(windows, not(test))))]
    Some(false)
}

/// This app's window in front on Windows, see `codenomad_host_process::foreground_window`.
pub(crate) fn front_window() -> Option<isize> {
    #[cfg(all(windows, not(test)))]
    return codenomad_host_process::foreground_window();
    #[cfg(not(all(windows, not(test))))]
    None
}

/// Authoritative dictation routing decision based on this device's `choice.json` preference.
/// When `Hex` is selected (or the preference file cannot be read), dictation MUST NEVER
/// fall back to uploading audio to a cloud speech API.
// Variants constructed on desktop and matched cross-platform.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DictationRoute {
    /// No engine chosen: the transcription service, or the system's when there is none.
    Unchosen,
    Api,
    System,
    HexReady,
    HexNotReady,
    PreferenceUnavailable,
}

/// Answers of `DeviceCheck` given before this are asked again.
#[cfg(not(any(target_arch = "wasm32", mobile)))]
static RECHECK: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

/// Asks about the devices again at the next check, so that one just connected is seen.
pub(crate) fn recheck_devices() {
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    {
        *RECHECK.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now());
    }
}

/// Whether a device or its program is there. Asking is slow, so an answer serves five seconds.
#[cfg(not(any(target_arch = "wasm32", mobile)))]
struct DeviceCheck(std::sync::Mutex<Option<(std::time::Instant, bool)>>);

#[cfg(not(any(target_arch = "wasm32", mobile)))]
impl DeviceCheck {
    const fn new() -> Self {
        Self(std::sync::Mutex::new(None))
    }

    fn get(&self, ask: impl FnOnce() -> bool) -> bool {
        let last = *self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, available)) = last
            && at.elapsed().as_secs() < 5
            && RECHECK
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_none_or(|since| at > since)
        {
            return available;
        }
        let available = ask();
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) =
            Some((std::time::Instant::now(), available));
        available
    }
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
        // An installed Hex is usable: the system's engine does not stand in for it.
        Ok(None) if hex::manifest::discover_installation(hex_root).is_none() => {
            DictationRoute::Unchosen
        }
        Ok(None | Some(hex::DictationEngine::Api)) => DictationRoute::Api,
        Ok(Some(hex::DictationEngine::System)) => DictationRoute::System,
        Ok(Some(hex::DictationEngine::Hex)) => {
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
            Ok(None) => DictationRoute::Unchosen,
            Ok(Some(hex::DictationEngine::Api)) => DictationRoute::Api,
            Ok(Some(hex::DictationEngine::System)) => DictationRoute::System,
            Ok(Some(hex::DictationEngine::Hex)) => DictationRoute::HexNotReady,
            Err(()) => DictationRoute::PreferenceUnavailable,
        };
    };
    resolve_dictation_route_from(&choice_path, &hex_root)
}

#[cfg(not(target_arch = "wasm32"))]
mod route_cache {
    use super::*;
    use std::{
        sync::{Arc, Mutex},
        time::{Duration, Instant},
    };

    #[cfg(not(test))]
    use std::sync::OnceLock;

    #[cfg(not(test))]
    const CACHE_TTL: Duration = Duration::from_secs(3);

    struct Entry {
        checked_at: Instant,
        route: DictationRoute,
    }

    #[derive(Default)]
    struct State {
        entry: Option<Entry>,
        generation: u64,
        refreshing: bool,
        rerun: bool,
        wakes: Vec<codenomad_client::Wake>,
    }

    pub(super) struct RouteCache {
        state: Arc<Mutex<State>>,
        ttl: Duration,
        probe: Arc<dyn Fn() -> DictationRoute + Send + Sync>,
    }

    impl RouteCache {
        pub(super) fn new(
            ttl: Duration,
            probe: impl Fn() -> DictationRoute + Send + Sync + 'static,
        ) -> Self {
            Self {
                state: Arc::new(Mutex::new(State::default())),
                ttl,
                probe: Arc::new(probe),
            }
        }

        fn spawn_worker(&self, spawn_generation: u64) {
            let shared = self.state.clone();
            let probe = self.probe.clone();
            let spawned = std::thread::Builder::new()
                .name("rune-hex-route-probe".into())
                .spawn(move || {
                    let mut current_generation = spawn_generation;
                    loop {
                        let route = probe();
                        let (next_generation, wakes) = {
                            let Ok(mut state) = shared.lock() else {
                                return;
                            };
                            if state.generation == current_generation {
                                state.entry = Some(Entry {
                                    checked_at: Instant::now(),
                                    route,
                                });
                            }
                            if state.rerun && !is_shutting_down() {
                                state.rerun = false;
                                (Some(state.generation), Vec::new())
                            } else {
                                state.refreshing = false;
                                (None, std::mem::take(&mut state.wakes))
                            }
                        };
                        if let Some(next_generation) = next_generation {
                            current_generation = next_generation;
                            continue;
                        }
                        for wake in wakes {
                            wake();
                        }
                        break;
                    }
                });
            if spawned.is_err()
                && let Ok(mut state) = self.state.lock()
            {
                state.refreshing = false;
                state.rerun = false;
                state.wakes.clear();
            }
        }

        pub(super) fn read(&self) -> DictationRoute {
            let (route, spawn_generation) = {
                let Ok(mut state) = self.state.lock() else {
                    return DictationRoute::PreferenceUnavailable;
                };
                // A phone reads one small file: the first press gets the stored choice.
                if cfg!(mobile) && state.entry.is_none() {
                    state.entry = Some(Entry {
                        checked_at: Instant::now(),
                        route: (self.probe)(),
                    });
                }
                let (route, needs_refresh) = if let Some(entry) = state.entry.as_ref() {
                    (entry.route, entry.checked_at.elapsed() >= self.ttl)
                } else {
                    // Fail closed (`PreferenceUnavailable`) while the first off-thread probe is in flight so
                    // the UI thread never blocks on synchronous filesystem I/O and never leaks audio to API.
                    (DictationRoute::PreferenceUnavailable, true)
                };
                let spawn_generation = if needs_refresh && !is_shutting_down() && !state.refreshing
                {
                    state.refreshing = true;
                    state.rerun = false;
                    Some(state.generation)
                } else {
                    None
                };
                (route, spawn_generation)
            };
            if let Some(spawn_generation) = spawn_generation {
                self.spawn_worker(spawn_generation);
            }
            route
        }

        pub(super) fn invalidate(&self, wake: Option<codenomad_client::Wake>) {
            let spawn_generation = {
                let Ok(mut state) = self.state.lock() else {
                    return;
                };
                state.generation = state.generation.wrapping_add(1);
                state.entry = None;
                if is_shutting_down() {
                    return;
                }
                if let Some(wake) = wake {
                    state.wakes.push(wake);
                }
                if state.refreshing {
                    state.rerun = true;
                    None
                } else {
                    state.refreshing = true;
                    state.rerun = false;
                    Some(state.generation)
                }
            };
            if let Some(spawn_generation) = spawn_generation {
                self.spawn_worker(spawn_generation);
            }
        }

        pub(super) fn set_known(&self, route: DictationRoute) {
            let wakes = {
                let Ok(mut state) = self.state.lock() else {
                    return;
                };
                state.generation = state.generation.wrapping_add(1);
                state.entry = Some(Entry {
                    checked_at: Instant::now(),
                    route,
                });
                state.rerun = false;
                std::mem::take(&mut state.wakes)
            };
            for wake in wakes {
                wake();
            }
        }
    }

    #[cfg(not(test))]
    static GLOBAL: OnceLock<RouteCache> = OnceLock::new();

    #[cfg(not(test))]
    fn global() -> &'static RouteCache {
        GLOBAL.get_or_init(|| RouteCache::new(CACHE_TTL, probe_dictation_route_blocking))
    }

    #[cfg(not(test))]
    pub(super) fn read() -> DictationRoute {
        global().read()
    }

    #[cfg(not(test))]
    pub(super) fn invalidate(wake: Option<codenomad_client::Wake>) {
        global().invalidate(wake);
    }

    #[cfg(not(test))]
    pub(super) fn set_known(route: DictationRoute) {
        global().set_known(route);
    }
}

#[cfg(all(not(target_arch = "wasm32"), not(test)))]
pub(crate) fn dictation_route() -> DictationRoute {
    // Nothing to choose there.
    if cfg!(target_os = "ios") {
        return DictationRoute::Api;
    }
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

/// Reads the stored choice now, for a caller that may block: the first cached read of a computer
/// still answers `PreferenceUnavailable`.
#[cfg(all(not(target_arch = "wasm32"), not(test)))]
pub(crate) fn refresh_dictation_route() {
    if !cfg!(target_os = "ios") {
        route_cache::set_known(probe_dictation_route_blocking());
    }
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn refresh_dictation_route() {}

/// Fresh, uncached authorization check immediately before uploading dictation audio to the API.
/// Matches `useDeviceDictation.ts`'s `authorizeApi()` privacy guarantee.
#[cfg(all(not(target_arch = "wasm32"), not(test)))]
pub(crate) fn authorize_api_upload() -> bool {
    cfg!(target_os = "ios")
        || matches!(
            hex::read_selected_engine(),
            Ok(None | Some(hex::DictationEngine::Api))
        )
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
    matches!(
        test_route::current(),
        DictationRoute::Unchosen | DictationRoute::Api
    )
}

/// Where a browser keeps this device's engine choice, `api` or `system`.
#[cfg(target_arch = "wasm32")]
pub(crate) const WEB_CHOICE_KEY: &str = "codenomad.speech.dictationEngine";

/// A browser's route from its stored `choice`. Without speech recognition, the server's
/// transcription is all there is.
#[cfg(any(target_arch = "wasm32", test))]
fn web_route(choice: Option<&str>, recognizer: bool) -> DictationRoute {
    match choice {
        _ if !recognizer => DictationRoute::Api,
        Some("api") => DictationRoute::Api,
        Some("system") => DictationRoute::System,
        _ => DictationRoute::Unchosen,
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn dictation_route() -> DictationRoute {
    let choice = web_sys::window()
        .and_then(|w| w.local_storage().ok().flatten())
        .and_then(|storage| storage.get_item(WEB_CHOICE_KEY).ok().flatten());
    web_route(choice.as_deref(), recognizer_available())
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn invalidate_dictation_route_cache(_wake: Option<codenomad_client::Wake>) {}

#[cfg(target_arch = "wasm32")]
pub(crate) fn authorize_api_upload() -> bool {
    matches!(
        dictation_route(),
        DictationRoute::Unchosen | DictationRoute::Api
    )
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

        // A missing choice.json is no choice.
        assert_eq!(
            resolve_dictation_route_from(&choice, &cache_root),
            DictationRoute::Unchosen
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
    fn a_browser_keeps_its_choice_only_where_it_can_recognize_speech() {
        use DictationRoute as Route;
        for (choice, route) in [
            (None, Route::Unchosen),
            (Some("api"), Route::Api),
            (Some("system"), Route::System),
            (Some("other"), Route::Unchosen),
        ] {
            assert_eq!(web_route(choice, true), route, "{choice:?}");
            assert_eq!(web_route(choice, false), Route::Api, "{choice:?}");
        }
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

    #[test]
    fn route_cache_invalidate_during_inflight_probe_reruns_and_wakes_and_fences_stale_result() {
        use std::sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
            mpsc,
        };
        use std::time::{Duration, Instant};

        let (entered_tx, entered_rx) = mpsc::channel::<usize>();
        let entered_tx = Mutex::new(entered_tx);
        let (release_tx, release_rx) = mpsc::channel::<DictationRoute>();
        let release_rx = Mutex::new(release_rx);
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_probe = calls.clone();

        let cache = route_cache::RouteCache::new(Duration::from_secs(60), move || {
            let n = calls_probe.fetch_add(1, Ordering::SeqCst) + 1;
            let _ = entered_tx.lock().unwrap().send(n);
            release_rx
                .lock()
                .unwrap()
                .recv()
                .expect("release probe result")
        });

        // Cold read fails closed and starts probe #1 with wake=None.
        assert_eq!(cache.read(), DictationRoute::PreferenceUnavailable);
        assert_eq!(entered_rx.recv_timeout(Duration::from_secs(2)).unwrap(), 1);

        // While probe #1 is in flight, invalidate arrives with a UI wake callback.
        let woke = Arc::new(AtomicUsize::new(0));
        let woke_cb = woke.clone();
        cache.invalidate(Some(Arc::new(move || {
            woke_cb.fetch_add(1, Ordering::SeqCst);
        })));

        // Probe #1 returns a stale route; cache must discard it and start probe #2.
        release_tx.send(DictationRoute::HexNotReady).unwrap();
        assert_eq!(entered_rx.recv_timeout(Duration::from_secs(2)).unwrap(), 2);
        assert_eq!(cache.read(), DictationRoute::PreferenceUnavailable);

        // Probe #2 returns the fresh route and wakes the caller.
        release_tx.send(DictationRoute::HexReady).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while woke.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(woke.load(Ordering::SeqCst), 1);
        assert_eq!(cache.read(), DictationRoute::HexReady);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn route_cache_set_known_fences_older_inflight_probe() {
        use std::sync::{Mutex, mpsc};
        use std::time::{Duration, Instant};

        let (entered_tx, entered_rx) = mpsc::channel::<()>();
        let entered_tx = Mutex::new(entered_tx);
        let (release_tx, release_rx) = mpsc::channel::<DictationRoute>();
        let release_rx = Mutex::new(release_rx);
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let done_tx = Mutex::new(done_tx);

        let cache = route_cache::RouteCache::new(Duration::from_secs(60), move || {
            let _ = entered_tx.lock().unwrap().send(());
            let route = release_rx
                .lock()
                .unwrap()
                .recv()
                .expect("release probe result");
            let _ = done_tx.lock().unwrap().send(());
            route
        });

        assert_eq!(cache.read(), DictationRoute::PreferenceUnavailable);
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();

        // Authoritative save updates the cache while probe #1 is still in flight.
        cache.set_known(DictationRoute::HexReady);
        assert_eq!(cache.read(), DictationRoute::HexReady);

        // Stale probe #1 completes with an older route and must not overwrite HexReady.
        release_tx.send(DictationRoute::Api).unwrap();
        done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let deadline = Instant::now() + Duration::from_millis(100);
        while Instant::now() < deadline {
            assert_eq!(cache.read(), DictationRoute::HexReady);
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
