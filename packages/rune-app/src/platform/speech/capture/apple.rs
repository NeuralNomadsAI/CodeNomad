use super::{
    CaptureHandle, Tail,
    pcm::{self, Mode, Pcm},
};
use crate::platform::speech::{
    capture::CaptureError,
    core_audio::{self, Input},
};
use codenomad_client::Wake;
use std::time::{Duration, Instant};

pub(super) use core_audio::available;

pub(super) fn start(
    rate: u32,
    max_audio_bytes: usize,
    tail: Tail,
    wake: Wake,
) -> Result<CaptureHandle, CaptureError> {
    pcm::spawn(wake, move |control, started| {
        let rate = pcm::capture_rate(rate);
        let mut pcm = Pcm::new(rate, max_audio_bytes).tailed(tail);
        if control() != Mode::Record || pcm.full() {
            return Err(CaptureError::Empty);
        }
        if !available() {
            return Err(CaptureError::Unavailable);
        }
        core_audio::ensure_permission(&|| control() == Mode::Record)?;
        if control() != Mode::Record {
            return Err(CaptureError::Empty);
        }
        let mut input = Input::new(rate)?;
        if control() != Mode::Record {
            return Err(CaptureError::Empty);
        }
        input.start()?;
        started();
        let deadline = Instant::now()
            + Duration::from_secs(crate::platform::speech::wav::MAX_RECORDING_SECONDS as u64);
        while control() == Mode::Record && Instant::now() < deadline {
            match input.read(Duration::from_millis(20)) {
                Ok(heard) => pcm.push(&heard),
                // A phone call or an unplugged microphone keeps what was already said.
                Err(error) => return pcm.finish().map_err(|_| error),
            }
            if pcm.full() {
                break;
            }
        }
        if control() == Mode::Cancel {
            return Err(CaptureError::Empty);
        }
        pcm.push(&input.finish()?);
        pcm.finish()
    })
}
