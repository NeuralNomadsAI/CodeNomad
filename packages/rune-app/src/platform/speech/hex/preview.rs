//! The words of a recording still being made: its latest audio, transcribed again as it grows.
use std::time::Duration;

use codenomad_client::{Sender, Wake};

use crate::platform::{
    self,
    speech::{CaptureEvent, HEX_PCM_RATE, capture::Tail, wav},
};

/// New audio worth another transcription, and the least worth a first one: one second.
const FRESH: usize = HEX_PCM_RATE as usize * 2;
const TICK: Duration = Duration::from_millis(200);
/// A release waits for the request in flight: one slower than this is the recording's last.
const SLOW: Duration = Duration::from_secs(1);

/// Sends [`CaptureEvent::Partial`] until the receiver of `events` is dropped, one request at a
/// time. A failure or a slow answer ends the preview without a word.
pub async fn follow(tail: Tail, events: Sender<CaptureEvent>, wake: Wake) {
    let mut seen = 0;
    while !events.is_closed() {
        let Some((total, pcm)) = tail.newer(seen, FRESH) else {
            platform::sleep(TICK).await;
            continue;
        };
        seen = total;
        let Some(wav) = wav::encode_mono_s16le_wav_at(&pcm, HEX_PCM_RATE) else {
            return;
        };
        let Some(install) = super::manifest::default_hex_cache_root()
            .and_then(|root| super::manifest::discover_installation(&root))
        else {
            return;
        };
        let wanted = || !events.is_closed();
        let Ok((words, took)) = super::shared_service().preview(install, wav, wanted).await else {
            return;
        };
        // A long silence keeps the words said before it.
        if !words.trim().is_empty() && events.try_send(CaptureEvent::Partial(words)).is_ok() {
            wake();
        }
        if took > SLOW {
            return;
        }
    }
}
