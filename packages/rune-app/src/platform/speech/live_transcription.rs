//! Live transcription of an API dictation: the audio streams to the server while it is recorded,
//! for the words shown meanwhile and for the transcription itself. A failure is silent:
//! [`LiveTranscription::finish`] answers `None` and the caller uploads the recording.
use codenomad_client::{Receiver, Sender};
#[cfg(target_arch = "wasm32")]
use codenomad_client::{Wake, backend::Backend};

#[cfg(target_arch = "wasm32")]
use super::{CaptureEvent, Tail};

/// The live transcription of one recording. Dropping it cancels it.
// The browser records no PCM and never starts one.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub struct LiveTranscription {
    /// The whole recording, once it is over.
    recording: Sender<Vec<u8>>,
    text: Receiver<String>,
}

impl LiveTranscription {
    /// The text of the whole `wav`, or `None` when it has to be uploaded instead.
    pub async fn finish(self, wav: &[u8]) -> Option<String> {
        self.recording.try_send(wav.to_vec()).ok()?;
        self.text.recv().await.ok()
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
        runtime::Instant,
    };

    use super::LiveTranscription;
    use crate::platform::{
        self,
        speech::{CaptureEvent, Tail, authorize_api_upload, wav},
    };

    const TICK: Duration = Duration::from_millis(100);
    /// How long the text may take after the recording ends. The server sends audio no faster than
    /// it was spoken, so it first catches up on what the provider's connection delayed.
    const FINAL_WAIT: Duration = Duration::from_secs(10);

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

    /// `recorded` closes when the dictation is cancelled: nothing more leaves then.
    async fn transcribe(
        backend: Backend,
        tail: Tail,
        recorded: Receiver<Vec<u8>>,
        words: Sender<CaptureEvent>,
        wake: Wake,
    ) -> Option<String> {
        // The capture knows its true rate once it has audio.
        let sample_rate = loop {
            if recorded.is_closed() {
                return None;
            }
            if let Some(rate) = tail.rate() {
                break rate;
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
        let (mut sent, mut deadline) = (0, None);
        while !recorded.is_closed() {
            if deadline.is_none() {
                if let Ok(recording) = recorded.try_recv() {
                    let pcm = wav::parse_pcm16_wav(&recording)?.pcm;
                    if !(session.push(pcm.get(sent..)?) && session.finish()) {
                        return None;
                    }
                    deadline = Some(Instant::now() + FINAL_WAIT);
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
                    Ok(DictationEvent::Final(text)) => return deadline.map(|_| text),
                    Ok(DictationEvent::Closed(_)) | Err(TryRecvError::Closed) => return None,
                    Err(TryRecvError::Empty) => break,
                }
            }
            if deadline.is_some_and(|at| Instant::now() >= at) {
                return None;
            }
            platform::sleep(TICK).await;
        }
        None
    }
}
