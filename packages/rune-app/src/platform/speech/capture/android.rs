use super::{
    CaptureError, CaptureHandle,
    pcm::{self, Mode, Pcm},
};
use crate::platform::speech::android;
use codenomad_client::Wake;

pub(super) use android::available;

pub(super) fn start(
    rate: u32,
    max_audio_bytes: usize,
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
