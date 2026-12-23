//! Who listens in a thread: the engine, its transcriptions, and the shortcut that opens Windows
//! voice typing.

use std::time::Duration;

use codenomad_client::{TryRecvError, bounded};
use rune::Tx;

use super::{active_backend, talk::Talk};
use crate::{
    State,
    backend::Backend,
    composer::speech::{Transcriber, loaded_capabilities, transcribes},
    platform::{
        self,
        speech::{
            API_MAX_PCM_BYTES, API_PCM_RATE, HEX_PCM_RATE, RecordedAudio, SystemDictation,
            choice::{self, Listener},
            live_audio::live_audio_available,
            recorded, wav,
        },
    },
};

/// The composer's rule. Android's system engine is the recognizer that reads recorded audio here:
/// the talk keeps the microphone.
pub(super) fn listener(server: Option<bool>) -> Option<Listener> {
    let system = platform::speech::system_dictation()
        .filter(|&engine| engine == SystemDictation::VoiceTyping || recorded::available());
    choice::listener(platform::speech::dictation_route(), server, system)
}

/// Whether the server transcribes, when the composer already read it from the same server.
pub(super) fn known_server(s: &State, backend: &Backend) -> Option<bool> {
    let composer = s.composer.picker.backend()?;
    if !composer.client.same_connection(&backend.client) {
        return None;
    }
    loaded_capabilities(s).map(transcribes)
}

/// Whether the device has what would listen: Windows voice typing needs no microphone here.
pub(super) fn can_listen(s: &State, backend: &Backend) -> bool {
    let typing = Listener::System(SystemDictation::VoiceTyping);
    let may_type = || platform::speech::system_dictation() == Some(SystemDictation::VoiceTyping);
    listener(known_server(s, backend)).map_or_else(may_type, |known| known == typing)
        || live_audio_available()
}

/// How long the reply field's focus and a held modifier are waited for, and between two tries.
const WAIT_SECONDS: f64 = 2.0;
const RETRY: Duration = Duration::from_millis(30);

/// One try at sending voice typing's shortcut, once the focus asked at the tap, applied after
/// that frame, is on the reply field. `None` to try again, `Some(false)` when it cannot be sent.
/// `send` gives `None` while a modifier is held.
pub(super) fn send_win_h(
    seen: &mut Option<(u64, f64)>,
    (frame, now): (u64, f64),
    focused: bool,
    in_front: bool,
    send: impl FnOnce() -> Option<bool>,
) -> Option<bool> {
    let (first, since) = *seen.get_or_insert((frame, now));
    if frame > first && focused {
        if !in_front {
            return Some(false);
        }
        if let Some(sent) = send() {
            return Some(sent);
        }
    }
    (now - since > WAIT_SECONDS).then_some(false)
}

impl Talk {
    /// Opens Windows voice typing when it is due, only in the window in front at the tap.
    /// `false` when it cannot be opened.
    pub(super) fn open_typing(&mut self, s: &State, tx: &mut Tx) -> bool {
        let Some(seen) = &mut self.win_h else {
            return true;
        };
        let draft = s.shell.direct.drafts.get(&self.thread);
        let focused = draft.is_some_and(|draft| draft.focused);
        let in_front = self.window.is_some() && platform::speech::front_window() == self.window;
        let send = platform::speech::open_voice_typing;
        match send_win_h(seen, (tx.frame_id(), tx.clock()), focused, in_front, send) {
            None => tx.wake_after(RETRY),
            Some(true) => self.win_h = None,
            Some(false) => return false,
        }
        true
    }

    /// Transcribes the utterances in order, one at a time.
    pub(super) fn transcribe(&mut self, s: &mut State) -> bool {
        let mut changed = false;
        if let Some((_, replies)) = &self.transcription {
            let result = replies.try_recv();
            if matches!(result, Err(TryRecvError::Empty)) {
                return false;
            }
            self.transcription = None;
            changed = true;
            match result {
                Ok(Ok(text)) if text.chars().any(char::is_alphanumeric) => {
                    if !self.words.is_empty() {
                        self.words.push(' ');
                    }
                    self.words.push_str(text.trim());
                    self.reading.skip();
                }
                Ok(Err(key)) => self.error = Some(key),
                _ => {}
            }
        }
        let Some(mut pcm) = self.utterances.pop_front() else {
            return changed;
        };
        let language = crate::settings::selected_locale(s);
        let Some(transcriber) = self
            .listener
            .zip(active_backend(s))
            .and_then(|(listener, backend)| transcriber(listener, &backend, language))
        else {
            self.error = Some("voice.command.setupDictation");
            return true;
        };
        let mut rate = HEX_PCM_RATE;
        // A long utterance fits the server's body limit at half the rate.
        if matches!(transcriber, Transcriber::Server(_)) && pcm.len() > API_MAX_PCM_BYTES {
            pcm = wav::resample_mono(&pcm, 1, rate, API_PCM_RATE);
            rate = API_PCM_RATE;
        }
        let Some(bytes) = wav::encode_mono_s16le_wav_at(&pcm, rate) else {
            return true;
        };
        let audio = RecordedAudio {
            bytes,
            mime_type: "audio/wav".into(),
            filename: "direct.wav".into(),
            canonical_wav: rate == HEX_PCM_RATE,
        };
        let (cancel, cancelled) = bounded(1);
        let (done, replies) = bounded(1);
        self.transcription = Some((cancel, replies));
        let wake = s.wake.clone();
        platform::spawn(async move {
            let Some(result) = transcriber.transcribe(audio, &cancelled).await else {
                return;
            };
            if done.send(result).await.is_ok() {
                wake();
            }
        });
        true
    }
}

/// Who writes the words of an utterance.
fn transcriber(
    listener: Listener,
    backend: &Backend,
    language: Option<&'static str>,
) -> Option<Transcriber> {
    match listener {
        Listener::Hex => Some(Transcriber::Hex),
        Listener::Server => Some(Transcriber::Server(backend.clone())),
        Listener::System(SystemDictation::Recognizer) => Some(Transcriber::Device(language)),
        Listener::System(SystemDictation::VoiceTyping) => None,
    }
}
