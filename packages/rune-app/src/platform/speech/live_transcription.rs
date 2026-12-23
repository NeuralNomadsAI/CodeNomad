//! Live transcription of an API dictation: the audio streams to the server while it is recorded,
//! for the words shown meanwhile and for the transcription itself. A failure is silent:
//! [`LiveTranscription::finish`] answers `None` and the caller uploads the recording.
use std::time::Duration;

use codenomad_client::{Receiver, Sender, runtime::recv_timeout};
#[cfg(target_arch = "wasm32")]
use codenomad_client::{Wake, backend::Backend};

#[cfg(target_arch = "wasm32")]
use super::{CaptureEvent, Tail};

/// How long the text may take after the recording ends. The server sends audio no faster than it
/// was spoken, so it first catches up on what the provider's connection delayed.
const FINAL_WAIT: Duration = Duration::from_secs(10);

/// The live transcription of one recording. Dropping it cancels it.
// The browser records no PCM and never starts one.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub struct LiveTranscription {
    /// The whole recording, once it is over.
    recording: Sender<Vec<u8>>,
    text: Receiver<String>,
}

impl LiveTranscription {
    /// The text of the whole `wav`, or `None` when it has to be uploaded instead: at the latest
    /// after [`FINAL_WAIT`], whatever holds the live transcription up.
    pub async fn finish(self, wav: &[u8]) -> Option<String> {
        self.recording.try_send(wav.to_vec()).ok()?;
        recv_timeout(&self.text, FINAL_WAIT).await
    }
}

#[cfg(target_arch = "wasm32")]
impl LiveTranscription {
    /// The browser records no PCM.
    pub fn start(_: Backend, _: Tail, _: Sender<CaptureEvent>, _: Wake) -> Option<Self> {
        None
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod stream {
    use std::{sync::Arc, time::Duration};

    use codenomad_client::{
        Receiver, Sender, TryRecvError, Wake,
        backend::Backend,
        bounded,
        live_voice::dictation::{self, DictationEvent, DictationStart},
    };

    use super::LiveTranscription;
    use crate::platform::{
        self,
        speech::{CaptureEvent, Tail, authorize_api_upload, wav},
    };

    const TICK: Duration = Duration::from_millis(100);

    impl LiveTranscription {
        /// Streams what `tail` reads of the recording and reports the words heard on `words`.
        pub fn start(
            backend: Backend,
            tail: Tail,
            words: Sender<CaptureEvent>,
            wake: Wake,
        ) -> Option<Self> {
            let (recording, recorded) = bounded(1);
            let (heard, text) = bounded(1);
            platform::spawn(async move {
                if let Some(whole) = transcribe(backend, tail, recorded, words, wake).await {
                    let _ = heard.send(whole).await;
                }
            });
            Some(Self { recording, text })
        }
    }

    /// `recorded` closes when the dictation is cancelled or no longer waits: nothing more leaves
    /// then.
    async fn transcribe(
        backend: Backend,
        tail: Tail,
        recorded: Receiver<Vec<u8>>,
        words: Sender<CaptureEvent>,
        wake: Wake,
    ) -> Option<String> {
        // The PCM of the finished recording.
        let mut whole = None;
        // The capture knows its true rate once its tail has audio. A very short recording ends
        // before that: its own rate and bytes stand in.
        let sample_rate = loop {
            if recorded.is_closed() {
                return None;
            }
            if let Some(rate) = tail.rate() {
                break rate;
            }
            if let Ok(recording) = recorded.try_recv() {
                let recording = wav::parse_pcm16_wav(&recording)?;
                whole = Some(recording.pcm);
                break recording.sample_rate;
            }
            platform::sleep(TICK).await;
        };
        // The device's engine choice is read again before any audio leaves.
        if !authorize_api_upload() {
            return None;
        }
        let start = DictationStart {
            sample_rate,
            language: None,
            prompt: None,
        };
        let (session, socket) = dictation::open_native(&backend, &start, Arc::new(|| {}));
        platform::spawn(socket);
        let (mut sent, mut ended) = (0, false);
        while !recorded.is_closed() {
            if !ended {
                // A change of the choice ends the live transcription before more audio leaves.
                if !authorize_api_upload() {
                    return None;
                }
                if whole.is_none()
                    && let Ok(recording) = recorded.try_recv()
                {
                    whole = Some(wav::parse_pcm16_wav(&recording)?.pcm);
                }
                if let Some(pcm) = &whole {
                    // Its end includes what the capture drained after the tail's last read.
                    if !(session.push(pcm.get(sent..)?) && session.finish()) {
                        return None;
                    }
                    ended = true;
                } else {
                    let pcm = tail.since(sent)?;
                    if !session.push(&pcm) {
                        return None;
                    }
                    sent += pcm.len();
                }
            }
            loop {
                match session.events.try_recv() {
                    Ok(DictationEvent::Ready) => {}
                    Ok(DictationEvent::Partial(text)) => {
                        // The whole text so far: the latest replaces one not yet shown.
                        if words.force_send(CaptureEvent::Partial(text)).is_ok() {
                            wake();
                        }
                    }
                    // A text that precedes the end of the recording is not the whole one.
                    Ok(DictationEvent::Final(text)) => return ended.then_some(text),
                    Ok(DictationEvent::Closed(_)) | Err(TryRecvError::Closed) => return None,
                    Err(TryRecvError::Empty) => break,
                }
            }
            platform::sleep(TICK).await;
        }
        None
    }
}
