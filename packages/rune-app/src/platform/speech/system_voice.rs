//! Speech synthesis by the device's own voices: text in, PCM out, nothing played.
#[cfg(any(target_os = "macos", target_os = "ios"))]
#[allow(unsafe_code)]
#[cfg_attr(test, allow(dead_code))]
mod apple;
#[cfg(all(unix, not(any(target_os = "macos", mobile))))]
#[cfg_attr(test, allow(dead_code))]
mod espeak;
#[cfg(windows)]
#[cfg_attr(test, allow(dead_code))]
mod winrt;

#[cfg(target_os = "android")]
use super::android::synthesis as engine;
#[cfg(any(target_os = "macos", target_os = "ios"))]
use apple as engine;
#[cfg(all(unix, not(any(target_os = "macos", mobile))))]
use espeak as engine;
#[cfg(windows)]
use winrt as engine;

/// Mono signed 16-bit little-endian PCM.
pub(crate) struct Spoken {
    pub sample_rate: u32,
    pub pcm: Vec<u8>,
}

pub(crate) fn available() -> bool {
    // Tests see only the voice they mock, on every computer.
    #[cfg(test)]
    return MOCK.get();
    #[cfg(all(not(test), not(target_arch = "wasm32")))]
    return engine::available();
    #[cfg(all(not(test), target_arch = "wasm32"))]
    false
}

#[cfg(test)]
std::thread_local! {
    static MOCK: std::cell::Cell<bool> = Default::default();
}

/// This device's choice to read with its own voices rather than a provider, kept as a marker file.
pub(crate) fn chosen() -> bool {
    #[cfg(any(test, target_arch = "wasm32"))]
    return CHOSEN.get();
    #[cfg(not(any(test, target_arch = "wasm32")))]
    return CHOSEN.load(std::sync::atomic::Ordering::Relaxed);
}

/// Keeps `chosen`. A choice that cannot be written is not taken.
pub(crate) fn choose(system: bool) {
    #[cfg(any(test, target_arch = "wasm32"))]
    CHOSEN.set(system);
    #[cfg(not(any(test, target_arch = "wasm32")))]
    {
        let Some(marker) = marker() else { return };
        let written = if system {
            marker
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| std::fs::write(&marker, []))
        } else {
            std::fs::remove_file(&marker)
        };
        if written.is_ok() || !system && !marker.exists() {
            CHOSEN.store(system, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

#[cfg(not(any(test, target_arch = "wasm32")))]
fn marker() -> Option<std::path::PathBuf> {
    let base = super::hex::manifest::desktop_user_data_base()?;
    Some(base.join("device-speech").join("read-with-system"))
}

#[cfg(not(any(test, target_arch = "wasm32")))]
static CHOSEN: std::sync::LazyLock<std::sync::atomic::AtomicBool> =
    std::sync::LazyLock::new(|| marker().is_some_and(|marker| marker.exists()).into());

// A browser offers no device voice; tests keep the choice to their thread.
#[cfg(any(test, target_arch = "wasm32"))]
std::thread_local! {
    static CHOSEN: std::cell::Cell<bool> = Default::default();
}

#[cfg(test)]
pub(crate) fn mock_system_voice(available: bool) -> super::MockReset {
    MOCK.set(available);
    super::MockReset(|| {
        MOCK.set(false);
        CHOSEN.set(false);
    })
}

/// `language` is a tag such as `fr`; `None` follows the system.
pub(crate) async fn synthesize(text: &str, language: Option<&str>) -> Option<Spoken> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let text = text.to_owned();
        let language = language.map(str::to_owned);
        let (done, spoken) = tokio::sync::oneshot::channel();
        // The engines block: dropping this future closes the channel, which their waits watch.
        std::thread::spawn(move || {
            let result = engine::synthesize(&text, language.as_deref(), &|| done.is_closed());
            let _ = done.send(result);
        });
        spoken.await.ok().flatten()
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (text, language);
        None
    }
}
