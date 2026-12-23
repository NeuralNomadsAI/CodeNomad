//! Voice in an open Direct thread: what the user says is sent to its agent as said, or typed into
//! the reply field by Windows, and the agent's new messages are read aloud.

use std::{
    collections::{HashSet, VecDeque},
    rc::Rc,
    time::Duration,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use codenomad_client::{
    Receiver, Sender, TryRecvError, bounded,
    direct::{DirectThread, Sender as Author},
    settings::speech::{
        SpeechCapabilitiesOutcome, SpeechPlaybackMode, SpeechTtsFormat, read_speech_capabilities,
    },
};
use rune::{El, Tx, edit::TextEdit};
use rune_theme_codenomad::{live_voice::CallStatus, shell::direct as theme};

use super::{
    View, active_backend, call,
    listen::{Detector, Heard},
    read::{OUTPUT_RATE, Reading, Source},
    submit_draft_reply,
};
use crate::{
    State,
    backend::Backend,
    composer::{
        live_voice,
        speech::{Transcriber, VoiceTyping, VoiceTypingStep, transcribes},
    },
    platform::{
        self,
        speech::{
            API_MAX_PCM_BYTES, API_PCM_RATE, CaptureError, HEX_PCM_RATE, RecordedAudio,
            SystemDictation,
            choice::{self, Listener, Voice},
            live_audio::{LiveAudioEvent, LiveAudioHandle, live_audio_available, start_live_audio},
            recorded, wav,
        },
    },
    screen,
    strings::t,
};

/// How often a reading held by unsent text is looked at again.
const HELD: Duration = Duration::from_millis(300);

pub(crate) struct Talk {
    thread: String,
    /// The server's speech settings, read at the tap, before anything listens.
    pub(super) setup: Option<Receiver<SpeechCapabilitiesOutcome>>,
    /// Whether the server transcribes; `None` when that could not be read.
    server: Option<bool>,
    /// The microphone, unless Windows voice typing takes the words.
    pub(super) audio: Option<LiveAudioHandle>,
    /// Windows voice typing writes into the reply field, and the user sends.
    pub(super) typing: bool,
    /// Its shortcut, still to be sent.
    win_h: Option<VoiceTyping>,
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

/// The composer's rule. Android's system engine is the recognizer that reads recorded audio here:
/// the talk keeps the microphone.
fn listener(server: Option<bool>) -> Option<Listener> {
    let system = platform::speech::system_dictation()
        .filter(|&engine| engine == SystemDictation::VoiceTyping || recorded::available());
    choice::listener(platform::speech::dictation_route(), server, system)
}

/// Who writes the words of an utterance.
fn transcriber(
    backend: &Backend,
    server: Option<bool>,
    language: Option<&'static str>,
) -> Option<Transcriber> {
    match listener(server)? {
        Listener::Hex => Some(Transcriber::Hex),
        Listener::Server => Some(Transcriber::Server(backend.clone())),
        Listener::System(SystemDictation::Recognizer) => Some(Transcriber::Device(language)),
        Listener::System(SystemDictation::VoiceTyping) => None,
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
    let device = live_audio_available()
        || platform::speech::system_dictation() == Some(SystemDictation::VoiceTyping);
    if !on && (active_backend(s).is_none() || !device) {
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
    // Windows types into the focused field, and only this window's handler can focus it.
    if platform::speech::system_dictation() == Some(SystemDictation::VoiceTyping) {
        tx.focus(theme::REPLY_INPUT_KEY, false);
    }
    let (done, setup) = bounded(1);
    let wake = s.wake.clone();
    platform::spawn(async move {
        let outcome = read_speech_capabilities(&backend).await;
        platform::speech::refresh_dictation_route();
        // Its first answer is slow, and kept.
        platform::speech::system_voice::available();
        let _ = done.send(outcome).await;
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
            if !talk.open(s, result.unwrap_or(SpeechCapabilitiesOutcome::Failed)) {
                return true;
            }
            changed = true;
        }
    }
    let Some(heard) = talk.listen(s) else {
        return true;
    };
    changed |= heard;
    changed |= talk.send_win_h(s, tx);
    changed |= talk.transcribe(s);
    if (talk.seen.is_some() || is_fresh(s))
        && let Some(detail) = s.shell.direct.details.get(&talk.thread)
    {
        talk.take_messages(detail);
    }
    if !talk.detector.speaking() {
        talk.read(s, tx);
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
    let pending = talk.reading.pending();
    if pending {
        talk.reading.stop(talk.audio.as_ref());
    }
    pending
}

impl Talk {
    pub(super) fn new(thread: String) -> Self {
        Self {
            thread,
            setup: None,
            server: None,
            audio: None,
            typing: false,
            win_h: None,
            detector: Detector::default(),
            utterances: VecDeque::new(),
            transcription: None,
            words: String::new(),
            seen: None,
            reading: Reading::default(),
            error: None,
        }
    }

    /// `None` when there is nothing to show: Windows draws its own bar while it listens.
    pub(super) fn status(&self) -> Option<CallStatus<'static>> {
        let reading = self.reading.audible();
        let key = if self.typing {
            if !reading {
                return None;
            }
            "voice.live.status.speaking"
        } else if self.audio.is_none() {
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
        Some(CallStatus {
            label: t(key),
            live: self.typing || self.audio.is_some(),
            failed: false,
            muted: false,
            level: self
                .audio
                .as_ref()
                .map_or(0.0, |audio| audio.activity_level(reading)),
        })
    }

    /// Readies the reading and whoever listens, or shows the settings when nothing can.
    fn open(&mut self, s: &mut State, outcome: SpeechCapabilitiesOutcome) -> bool {
        let Some(backend) = active_backend(s) else {
            return false;
        };
        let (server, caps) = match outcome {
            SpeechCapabilitiesOutcome::Loaded(caps) => (Some(transcribes(&caps)), Some(caps)),
            SpeechCapabilitiesOutcome::Unsupported => (Some(false), None),
            SpeechCapabilitiesOutcome::Failed => (None, None),
        };
        let Some(listener) = listener(server) else {
            crate::settings::open_voice(s);
            return false;
        };
        self.server = server;
        self.reading.voice = choice::voice(
            caps.as_deref(),
            SpeechPlaybackMode::Buffered,
            SpeechTtsFormat::Wav,
        )
        .map(|voice| match voice {
            Voice::Server => Source::Server(backend),
            Voice::Device => Source::Device,
        });
        if listener == Listener::System(SystemDictation::VoiceTyping) {
            self.typing = true;
            self.win_h = Some(VoiceTyping::default());
            return true;
        }
        match start_live_audio(HEX_PCM_RATE, OUTPUT_RATE, false, s.wake.clone()) {
            Ok(audio) => {
                self.audio = Some(audio);
                true
            }
            Err(error) => {
                report(s, &self.thread, error);
                false
            }
        }
    }

    /// Sends Windows voice typing's shortcut, once, when the reply field has the focus.
    fn send_win_h(&mut self, s: &State, tx: &mut Tx) -> bool {
        let Some(request) = &mut self.win_h else {
            return false;
        };
        let draft = s.shell.direct.drafts.get(&self.thread);
        let focused = draft.is_some_and(|draft| draft.focused);
        let focus = |tx: &mut Tx| tx.focus(theme::REPLY_INPUT_KEY, false);
        match request.poll(tx, focused, focus) {
            VoiceTypingStep::Wait { first } => return first,
            VoiceTypingStep::Done => {}
            VoiceTypingStep::Refused => {
                self.error = Some("promptInput.voiceInput.error.transcribe");
            }
        }
        self.win_h = None;
        true
    }

    /// Reads on. Windows voice typing cannot be closed from here and may hear the loudspeaker:
    /// nothing starts while the reply field holds unsent text.
    fn read(&mut self, s: &State, tx: &mut Tx) {
        if !self.typing && self.audio.is_none() {
            return;
        }
        let draft = s.shell.direct.drafts.get(&self.thread);
        let hold = self.typing
            && draft.is_some_and(|draft| !draft.text.trim().is_empty() || draft.is_composing());
        let language = crate::settings::selected_locale(s);
        self.reading
            .advance(self.audio.as_ref(), hold, language, &s.wake);
        // A delivered reply empties the field without another wake.
        if hold && self.reading.pending() {
            tx.wake_after(HELD);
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
                        Some(Heard::Started) => self.reading.stop(Some(audio)),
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
        let language = crate::settings::selected_locale(s);
        let Some(transcriber) =
            active_backend(s).and_then(|backend| transcriber(&backend, self.server, language))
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
