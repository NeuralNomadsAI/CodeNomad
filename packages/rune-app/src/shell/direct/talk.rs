//! Voice in an open Direct thread: what the user says is sent to its agent as said, and the
//! agent's new messages are read aloud.

use std::{
    collections::{HashSet, VecDeque},
    rc::Rc,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use codenomad_client::{
    Receiver, Sender, TryRecvError, bounded,
    direct::{DirectThread, Sender as Author},
    settings::speech::{SpeechCapabilities, SpeechCapabilitiesOutcome, read_speech_capabilities},
};
use rune::{El, Tx, edit::TextEdit};
use rune_theme_codenomad::{live_voice::CallStatus, shell::direct as theme};

use super::{
    View, active_backend, call,
    listen::{Detector, Heard},
    read::{OUTPUT_RATE, Reading, Voice},
    submit_draft_reply,
};
use crate::{
    State,
    backend::Backend,
    composer::{
        live_voice,
        speech::{Transcriber, transcribes},
    },
    platform::{
        self,
        speech::{
            API_MAX_PCM_BYTES, API_PCM_RATE, CaptureError, DictationRoute, HEX_PCM_RATE,
            RecordedAudio,
            live_audio::{LiveAudioEvent, LiveAudioHandle, live_audio_available, start_live_audio},
            recorded, wav,
        },
    },
    screen,
    strings::t,
};

type Setup = Option<Box<SpeechCapabilities>>;

pub(crate) struct Talk {
    thread: String,
    /// The server's speech settings, read at the tap, before the microphone opens.
    setup: Option<Receiver<Setup>>,
    capabilities: Setup,
    pub(super) audio: Option<LiveAudioHandle>,
    detector: Detector,
    utterances: VecDeque<Vec<u8>>,
    transcription: Option<(Sender<()>, Receiver<Result<String, &'static str>>)>,
    /// Transcribed and not sent yet.
    pub(super) words: String,
    /// The messages not to read: those there at the tap and those queued since. `None` until
    /// the thread has loaded.
    seen: Option<HashSet<String>>,
    pub(super) reading: Reading,
    /// Why the last utterance was lost.
    error: Option<&'static str>,
}

/// Who writes the words; `None` when nothing usable is set up.
fn transcriber(
    backend: &Backend,
    caps: Option<&SpeechCapabilities>,
    language: Option<&'static str>,
) -> Option<Transcriber> {
    let server = || {
        caps.is_some_and(transcribes)
            .then(|| Transcriber::Server(backend.clone()))
    };
    let device = || recorded::available().then_some(Transcriber::Device(language));
    match platform::speech::dictation_route() {
        DictationRoute::HexReady => Some(Transcriber::Hex),
        DictationRoute::Api => server(),
        DictationRoute::Unchosen => server().or_else(device),
        DictationRoute::System => device(),
        DictationRoute::HexNotReady | DictationRoute::PreferenceUnavailable => None,
    }
}

/// The thread was left, or another voice feature started.
fn over(s: &State, thread: &str) -> bool {
    !s.shell.direct.opened
        || !matches!(&s.shell.direct.view, View::Thread(open) if open == thread)
        || s.composer.voice.is_recording()
        || s.composer.live_voice.is_running()
        || s.transcript_display.messages.speech.is_active()
}

fn report(s: &mut State, thread: &str, error: CaptureError) {
    let key = if error == CaptureError::PermissionDenied {
        "voice.live.status.permission"
    } else {
        "voice.live.status.device"
    };
    s.shell.direct.send_error = Some((thread.to_owned(), key));
}

/// The open thread is up to date, so its messages are those there now.
fn is_fresh(s: &State) -> bool {
    s.shell.direct.thread_dirty.is_none() && s.shell.direct.thread_in_flight.is_none()
}

pub(super) fn button(s: &State, scope: &Rc<()>) -> Option<El> {
    let on = s.shell.direct.talk.is_some();
    if !on && (active_backend(s).is_none() || !live_audio_available()) {
        return None;
    }
    Some(theme::talk_button(
        t("voice.command.conversation"),
        on,
        screen::action_tx(scope, toggle),
    ))
}

fn toggle(s: &mut State, tx: &mut Tx) {
    tx.instant();
    if s.shell.direct.talk.take().is_some() {
        return;
    }
    let View::Thread(thread) = &s.shell.direct.view else {
        return;
    };
    let thread = thread.clone();
    let Some(backend) = active_backend(s) else {
        return;
    };
    // One voice at a time.
    call::hang_up(s);
    live_voice::silence_other_voices(s);
    live_voice::dismiss(s);
    s.shell.direct.send_error = None;
    let (done, setup) = bounded(1);
    let wake = s.wake.clone();
    platform::spawn(async move {
        let caps = match read_speech_capabilities(&backend).await {
            SpeechCapabilitiesOutcome::Loaded(caps) => Some(caps),
            _ => None,
        };
        platform::speech::refresh_dictation_route();
        // Its first answer is slow, and kept.
        platform::speech::system_voice::available();
        let _ = done.send(caps).await;
        wake();
    });
    let mut talk = Talk::new(thread);
    talk.setup = Some(setup);
    s.shell.direct.talk = Some(Box::new(talk));
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    // Dropping the talk closes the microphone and cancels its requests.
    let Some(mut talk) = s.shell.direct.talk.take() else {
        return false;
    };
    if over(s, &talk.thread) {
        return true;
    }
    let mut changed = false;
    if let Some(setup) = &talk.setup {
        let result = setup.try_recv();
        if !matches!(result, Err(TryRecvError::Empty)) {
            talk.setup = None;
            if !talk.open(s, result.ok().flatten()) {
                return true;
            }
            changed = true;
        }
    }
    let Some(heard) = talk.listen(s) else {
        return true;
    };
    changed |= heard;
    changed |= talk.transcribe(s);
    if (talk.seen.is_some() || is_fresh(s))
        && let Some(detail) = s.shell.direct.details.get(&talk.thread)
    {
        talk.take_messages(detail);
    }
    if !talk.detector.speaking()
        && let Some(audio) = &talk.audio
    {
        let language = crate::settings::selected_locale(s);
        talk.reading.advance(audio, language, &s.wake);
    }
    // Words wait for the end of speech, of its transcription and of the reply on its way.
    let send = !talk.words.is_empty()
        && !talk.detector.speaking()
        && talk.utterances.is_empty()
        && talk.transcription.is_none()
        && !s.shell.direct.is_sending(&talk.thread);
    let words = send.then(|| std::mem::take(&mut talk.words));
    let error = talk.error.take().map(|key| (talk.thread.clone(), key));
    s.shell.direct.talk = Some(talk);
    if let Some(words) = words {
        // Through the field, which keeps the words if the send fails.
        let draft = s.shell.direct.active_draft_mut();
        let text = if draft.text.trim().is_empty() {
            words
        } else {
            format!("{} {words}", draft.text.trim_end())
        };
        *draft = TextEdit::new(&text);
        submit_draft_reply(s, tx);
        changed = true;
    }
    // After the send, which clears the previous error.
    if error.is_some() {
        s.shell.direct.send_error = error;
    }
    changed
}

/// Drops the words not sent yet, else stops the reading; `false` leaves Escape to Direct.
pub(super) fn escape(s: &mut State) -> bool {
    let Some(talk) = &mut s.shell.direct.talk else {
        return false;
    };
    if talk.detector.speaking()
        || !talk.utterances.is_empty()
        || talk.transcription.is_some()
        || !talk.words.is_empty()
    {
        talk.detector.discard();
        talk.utterances.clear();
        talk.transcription = None;
        talk.words.clear();
        return true;
    }
    match &talk.audio {
        Some(audio) if talk.reading.pending() => {
            talk.reading.stop(audio);
            true
        }
        _ => false,
    }
}

impl Talk {
    pub(super) fn new(thread: String) -> Self {
        Self {
            thread,
            setup: None,
            capabilities: None,
            audio: None,
            detector: Detector::default(),
            utterances: VecDeque::new(),
            transcription: None,
            words: String::new(),
            seen: None,
            reading: Reading::default(),
            error: None,
        }
    }

    pub(super) fn status(&self) -> CallStatus<'static> {
        let reading = self.reading.audible();
        let key = if self.audio.is_none() {
            "voice.live.status.connecting"
        } else if self.detector.speaking() {
            "voice.live.status.listening"
        } else if self.transcription.is_some() || !self.utterances.is_empty() {
            "promptInput.voiceInput.transcribing.title"
        } else if reading {
            "voice.live.status.speaking"
        } else {
            "voice.live.status.listening"
        };
        CallStatus {
            label: t(key),
            live: self.audio.is_some(),
            failed: false,
            muted: false,
            level: self
                .audio
                .as_ref()
                .map_or(0.0, |audio| audio.activity_level(reading)),
        }
    }

    /// Opens the microphone, or shows what is missing.
    fn open(&mut self, s: &mut State, caps: Setup) -> bool {
        let Some(backend) = active_backend(s) else {
            return false;
        };
        let voice = Voice::choose(&backend, caps.as_deref());
        let language = crate::settings::selected_locale(s);
        if voice.is_none() || transcriber(&backend, caps.as_deref(), language).is_none() {
            crate::settings::open_voice(s);
            return false;
        }
        match start_live_audio(HEX_PCM_RATE, OUTPUT_RATE, false, s.wake.clone()) {
            Ok(audio) => {
                self.audio = Some(audio);
                self.reading.voice = voice;
                self.capabilities = caps;
                true
            }
            Err(error) => {
                report(s, &self.thread, error);
                false
            }
        }
    }

    /// Hears the microphone. `None` when its device failed.
    fn listen(&mut self, s: &mut State) -> Option<bool> {
        let mut changed = false;
        let Some(audio) = &self.audio else {
            return Some(changed);
        };
        while let Ok(event) = audio.events.try_recv() {
            changed = true;
            match event {
                LiveAudioEvent::InputPcm { pcm_base64, rms } => {
                    let Ok(pcm) = STANDARD.decode(pcm_base64) else {
                        continue;
                    };
                    match self.detector.hear(&pcm, rms, self.reading.audible()) {
                        // Speaking over the reading stops it.
                        Some(Heard::Started) => self.reading.stop(audio),
                        Some(Heard::Speech(speech)) => self.utterances.push_back(speech),
                        None => {}
                    }
                }
                LiveAudioEvent::PlaybackChanged(_) => {}
                LiveAudioEvent::Error(error) => {
                    report(s, &self.thread, error);
                    return None;
                }
            }
        }
        Some(changed)
    }

    /// Transcribes the utterances in order, one at a time.
    fn transcribe(&mut self, s: &mut State) -> bool {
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
                }
                Ok(Err(key)) => self.error = Some(key),
                _ => {}
            }
        }
        let Some(mut pcm) = self.utterances.pop_front() else {
            return changed;
        };
        let caps = self.capabilities.as_deref();
        let language = crate::settings::selected_locale(s);
        let Some(transcriber) =
            active_backend(s).and_then(|backend| transcriber(&backend, caps, language))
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

    /// Queues the agent messages that arrived since the tap.
    fn take_messages(&mut self, thread: &DirectThread) {
        let Some(seen) = &mut self.seen else {
            self.seen = Some(thread.messages.iter().map(|m| m.id.clone()).collect());
            return;
        };
        for message in &thread.messages {
            if message.sender == Author::Agent && !seen.contains(&message.id) {
                seen.insert(message.id.clone());
                self.reading.add(message);
            }
        }
    }
}
