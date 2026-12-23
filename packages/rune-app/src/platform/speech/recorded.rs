//! Transcription of audio the app recorded itself, by the device's own recognizer: it keeps the
//! microphone, and the audio stays on the device.
// Its caller is not wired yet.
#![allow(dead_code)]

#[cfg(target_os = "android")]
use super::android::recognition;

/// Android 13 and later with an on-device recognizer; nowhere else.
pub(crate) fn available() -> bool {
    #[cfg(target_os = "android")]
    return recognition::recorded_available();
    #[cfg(not(target_os = "android"))]
    false
}

/// `pcm` is mono signed 16-bit little-endian; `language` is a tag such as `fr`, `None` follows the
/// system. `None` on failure, `Some("")` when nothing was said. Dropping the future cancels.
pub(crate) async fn recognize_pcm(
    pcm: Vec<u8>,
    sample_rate: u32,
    language: Option<&'static str>,
) -> Option<String> {
    #[cfg(target_os = "android")]
    {
        let (done, words) = tokio::sync::oneshot::channel();
        // The wait blocks: dropping this future closes the channel, which it watches.
        std::thread::spawn(move || {
            let language = language.unwrap_or_default();
            let result = recognition::transcribe(&pcm, sample_rate, language, &|| done.is_closed());
            let _ = done.send(result);
        });
        words.await.ok().flatten()
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (pcm, sample_rate, language);
        None
    }
}
