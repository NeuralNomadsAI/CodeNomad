use super::{
    CaptureError, CaptureEvent, CaptureHandle, Tail,
    pcm::{self, Mode, Pcm},
};
use crate::platform::speech::android::{self, recognition};
use codenomad_client::Wake;

pub(super) use android::available;
pub(super) use recognition::available as recognizer_available;

/// Dictation by the phone's recognizer, which ends on the words instead of the audio.
pub(super) fn recognize(
    language: Option<&'static str>,
    wake: Wake,
) -> Result<CaptureHandle, CaptureError> {
    pcm::spawn_event(wake, move |control, started, partial| {
        let heard = recognition::listen(
            language.unwrap_or_default(),
            &|| control() == Mode::Cancel,
            &|| control() == Mode::Finish,
            started,
            partial,
        );
        match heard {
            Ok(text) => CaptureEvent::Heard(text),
            Err(error) => CaptureEvent::Finished(Err(error)),
        }
    })
}

pub(super) fn start(
    rate: u32,
    max_audio_bytes: usize,
    // Hex, which previews from it, runs on computers only.
    _tail: Tail,
    wake: Wake,
) -> Result<CaptureHandle, CaptureError> {
    pcm::spawn(wake, move |control, started| {
        let rate = pcm::capture_rate(rate);
        let mut pcm = Pcm::new(rate, max_audio_bytes);
        let mut waiting = true;
        let ended = android::stream_input(rate, false, |chunk| {
            if !chunk.is_empty() && std::mem::take(&mut waiting) {
                started();
            }
            pcm.push(chunk);
            control() == Mode::Record && !pcm.full()
        });
        if control() == Mode::Cancel {
            return Err(CaptureError::Empty);
        }
        // A phone call that takes the microphone keeps what was already said.
        pcm.finish().map_err(|empty| ended.err().unwrap_or(empty))
    })
}
