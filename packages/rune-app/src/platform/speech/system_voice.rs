//! Speech synthesis by the device's own voices: text in, PCM out, nothing played.
// Nothing reads messages aloud through it yet.
#![allow(dead_code)]

#[cfg(windows)]
mod winrt;

#[cfg(target_os = "android")]
use super::android::synthesis as engine;
#[cfg(windows)]
use winrt as engine;

/// Mono signed 16-bit little-endian PCM.
pub(crate) struct Spoken {
    pub sample_rate: u32,
    pub pcm: Vec<u8>,
}

pub(crate) fn available() -> bool {
    #[cfg(any(windows, target_os = "android"))]
    return engine::available();
    #[cfg(not(any(windows, target_os = "android")))]
    false
}

/// `language` is a tag such as `fr`; `None` follows the system.
pub(crate) async fn synthesize(text: &str, language: Option<&str>) -> Option<Spoken> {
    #[cfg(any(windows, target_os = "android"))]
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
    #[cfg(not(any(windows, target_os = "android")))]
    {
        let _ = (text, language);
        None
    }
}
