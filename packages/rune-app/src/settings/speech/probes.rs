//! Audio input and playback test probes for Preferences → Voice.
use super::Speech;
use crate::{
    platform,
    settings::preferences::{Owner, Preferences},
};
use codenomad_client::{
    Receiver, Sender, bounded,
    settings::speech::{SpeechPlaybackMode, normalize_speech_settings},
};
use rune::Waker;

pub(in crate::settings) enum TestInputPhase {
    Idle,
    Recording {
        started: bool,
        handle: platform::speech::CaptureHandle,
    },
    Transcribing {
        cancel: Sender<()>,
        replies: Receiver<Result<String, &'static str>>,
    },
}

impl Default for TestInputPhase {
    fn default() -> Self {
        Self::Idle
    }
}

pub(in crate::settings) enum TestPlaybackPhase {
    Idle,
    Generating {
        cancel: Sender<()>,
        replies: platform::speech::playback::Replies,
    },
    Playing(platform::speech::PlaybackHandle),
}

impl Default for TestPlaybackPhase {
    fn default() -> Self {
        Self::Idle
    }
}

impl Speech {
    pub(in crate::settings) fn stop_test_input(&mut self) {
        match std::mem::replace(&mut self.test_input, TestInputPhase::Idle) {
            TestInputPhase::Idle => {}
            TestInputPhase::Recording { mut handle, .. } => handle.cancel(),
            TestInputPhase::Transcribing { cancel, .. } => {
                cancel.close();
            }
        }
    }

    pub(in crate::settings) fn stop_test_playback(&mut self) {
        match std::mem::replace(&mut self.test_playback, TestPlaybackPhase::Idle) {
            TestPlaybackPhase::Idle => {}
            TestPlaybackPhase::Generating { cancel, .. } => {
                cancel.close();
            }
            TestPlaybackPhase::Playing(mut handle) => handle.stop(),
        }
    }

    pub(super) fn can_test_input(&self, prefs: &Preferences) -> bool {
        prefs.can_retry()
            && !prefs.is_transport_lost()
            && platform::speech::microphone_available()
            && self
                .loaded_capabilities()
                .is_some_and(|c| c.available && c.supports_stt && c.stt_configured)
    }

    pub(in crate::settings) fn toggle_test_input(&mut self, prefs: &Preferences) {
        match &mut self.test_input {
            TestInputPhase::Recording { handle, .. } => {
                handle.finish();
                return;
            }
            TestInputPhase::Transcribing { .. } => {
                self.stop_test_input();
                return;
            }
            TestInputPhase::Idle => {}
        }
        let Some(wake) = self.wake.clone() else {
            return;
        };
        if !self.can_test_input(prefs) {
            return;
        }
        self.stop_test_playback();
        self.test_input_result = None;
        self.test_input_error = None;
        // This explicit API test is independent of the composer's dictation engine.
        match platform::speech::start_capture(
            platform::speech::API_PCM_RATE,
            platform::speech::API_MAX_PCM_BYTES,
            wake,
        ) {
            Ok(handle) => {
                self.test_input = TestInputPhase::Recording {
                    started: false,
                    handle,
                };
            }
            Err(platform::speech::CaptureError::PermissionDenied) => {
                self.test_input_error = Some(platform::speech::permission_error_key());
            }
            Err(_) => {
                self.test_input_error = Some("promptInput.voiceInput.error.transcribe");
            }
        }
    }

    pub(in crate::settings) fn toggle_test_playback(
        &mut self,
        prefs: Option<&Preferences>,
        device: &Preferences,
    ) {
        use codenomad_client::settings::speech::{SpeechPlaybackSupport, speech_playback_support};

        if !matches!(self.test_playback, TestPlaybackPhase::Idle) {
            self.stop_test_playback();
            return;
        }
        let Some(wake) = self.wake.clone() else {
            return;
        };
        if !platform::speech::playback_available() {
            return;
        }
        let (cancel, replies) = if self.reads_with_system() {
            self.stop_test_input();
            self.test_playback_error = None;
            let (sample_text, language) = system_test_playback_request(device);
            platform::speech::playback::synthesize_device(sample_text, language, wake)
        } else {
            let sample_text = crate::strings::t("settings.speech.testPlayback.sample").to_owned();
            let Some(backend) = prefs.and_then(|prefs| prefs.backend.clone()) else {
                return;
            };
            self.stop_test_input();
            self.test_playback_error = None;
            let saved = normalize_speech_settings(device.saved(Owner::Server));
            let mode = if self.loaded_capabilities().is_some_and(|caps| {
                speech_playback_support(saved.playback_mode, saved.tts_format, caps)
                    == SpeechPlaybackSupport::Available
            }) {
                saved.playback_mode
            } else {
                SpeechPlaybackMode::Buffered
            };
            let format = saved.tts_format;
            platform::speech::playback::synthesize(backend, sample_text, format, mode, wake)
        };
        self.test_playback = TestPlaybackPhase::Generating { cancel, replies };
    }

    pub(super) fn poll_tests(&mut self, prefs: Option<&Preferences>, wake: &Waker) -> bool {
        let mut changed = false;

        let mut finish_recording = None;
        let mut recording_closed = false;
        if let TestInputPhase::Recording { started, handle } = &mut self.test_input {
            loop {
                match handle.events.try_recv() {
                    Ok(ev) => {
                        changed = true;
                        match ev {
                            platform::speech::CaptureEvent::Started => *started = true,
                            platform::speech::CaptureEvent::Finished(res) => {
                                finish_recording = Some(res);
                                break;
                            }
                            // The input test records audio: nothing recognizes it here.
                            platform::speech::CaptureEvent::Heard(_)
                            | platform::speech::CaptureEvent::Partial(_) => {}
                        }
                    }
                    Err(codenomad_client::TryRecvError::Empty) => break,
                    Err(codenomad_client::TryRecvError::Closed) => {
                        recording_closed = true;
                        break;
                    }
                }
            }
        }
        if recording_closed {
            self.test_input = TestInputPhase::Idle;
            self.test_input_error = Some("promptInput.voiceInput.error.transcribe");
            changed = true;
        } else if let Some(result) = finish_recording {
            self.test_input = TestInputPhase::Idle;
            match (result, prefs.and_then(|prefs| prefs.backend.clone())) {
                (Ok(audio), Some(backend)) => {
                    let (cancel, cancelled) = bounded(1);
                    let (tx, rx) = bounded(1);
                    self.test_input = TestInputPhase::Transcribing {
                        cancel,
                        replies: rx,
                    };
                    let wake = wake.clone();
                    platform::spawn(async move {
                        let req = codenomad_client::speech::TranscribeAudioRequest {
                            audio: audio.bytes,
                            mime_type: audio.mime_type,
                            filename: Some(audio.filename),
                            language: None,
                            prompt: None,
                        };
                        let Some(outcome) = platform::reads::cancellable(
                            &cancelled,
                            codenomad_client::speech::transcribe_audio(&backend, req),
                        )
                        .await
                        else {
                            return;
                        };
                        let res = outcome
                            .map(|resp| resp.text)
                            .map_err(|_| "promptInput.voiceInput.error.transcribe");
                        if tx.send(res).await.is_ok() {
                            wake();
                        }
                    });
                }
                (Err(platform::speech::CaptureError::Empty), _) => {
                    self.test_input_error = Some("settings.speech.testInput.empty");
                }
                (Err(platform::speech::CaptureError::PermissionDenied), _) => {
                    self.test_input_error = Some(platform::speech::permission_error_key());
                }
                _ => {
                    self.test_input_error = Some("promptInput.voiceInput.error.transcribe");
                }
            }
            changed = true;
        }
        let mut transcribe_done: Option<Option<Result<String, &'static str>>> = None;
        if let TestInputPhase::Transcribing { replies, .. } = &self.test_input {
            match replies.try_recv() {
                Ok(res) => transcribe_done = Some(Some(res)),
                Err(codenomad_client::TryRecvError::Closed) => transcribe_done = Some(None),
                Err(codenomad_client::TryRecvError::Empty) => {}
            }
        }
        if let Some(done) = transcribe_done {
            self.test_input = TestInputPhase::Idle;
            match done {
                Some(Ok(text)) if !text.trim().is_empty() => {
                    self.test_input_result = Some(text.trim().to_owned());
                    self.test_input_error = None;
                }
                Some(Ok(_)) => {
                    self.test_input_error = Some("settings.speech.testInput.empty");
                }
                Some(Err(err)) => {
                    self.test_input_error = Some(err);
                }
                None => {}
            }
            changed = true;
        }

        let mut synth_done = None;
        if let TestPlaybackPhase::Generating { replies, .. } = &self.test_playback {
            match replies.try_recv() {
                Ok(res) => synth_done = Some(Some(res)),
                Err(codenomad_client::TryRecvError::Closed) => synth_done = Some(None),
                Err(codenomad_client::TryRecvError::Empty) => {}
            }
        }
        if let Some(done) = synth_done {
            self.test_playback = TestPlaybackPhase::Idle;
            match done.map(|result| platform::speech::play_audio(result, wake.clone())) {
                Some(Ok(handle)) => self.test_playback = TestPlaybackPhase::Playing(handle),
                Some(Err(_)) => {
                    self.test_playback_error = Some("messageItem.actions.speak.error.generate");
                }
                None => {}
            }
            changed = true;
        }
        let mut playback_done: Option<Option<platform::speech::PlaybackOutcome>> = None;
        if let TestPlaybackPhase::Playing(handle) = &self.test_playback {
            match handle.done.try_recv() {
                Ok(outcome) => playback_done = Some(Some(outcome)),
                Err(codenomad_client::TryRecvError::Closed) => playback_done = Some(None),
                Err(codenomad_client::TryRecvError::Empty) => {}
            }
        }
        if let Some(outcome) = playback_done {
            self.test_playback = TestPlaybackPhase::Idle;
            if outcome == Some(platform::speech::PlaybackOutcome::Failed) {
                self.test_playback_error = Some("messageItem.actions.speak.error.generate");
            }
            changed = true;
        }

        changed
    }
}

fn system_test_playback_request(device: &Preferences) -> (String, Option<&'static str>) {
    let language = device.speech_locale();
    let sample = if device.use_system_regional_settings() {
        rune_theme_codenomad::catalogue::message(
            crate::strings::system_locale(),
            "settings.speech.testPlayback.sample",
        )
        .unwrap_or_else(|| crate::strings::t("settings.speech.testPlayback.sample"))
    } else {
        crate::strings::t("settings.speech.testPlayback.sample")
    };
    (sample.to_owned(), language)
}

#[cfg(test)]
#[test]
fn system_test_playback_follows_regional_settings_toggle() {
    let mut prefs = Preferences::default();
    prefs.fixture();
    prefs.fixture_locale("en");
    let (sample_off, lang_off) =
        crate::strings::with_locale("en", || system_test_playback_request(&prefs));
    assert_eq!(lang_off, Some("en"));
    assert_eq!(
        sample_off,
        crate::strings::with_locale("en", || crate::strings::t(
            "settings.speech.testPlayback.sample"
        ))
    );
    prefs.fixture_settings(serde_json::json!({
        "locale": "en",
        "useSystemRegionalSettings": true,
    }));
    let (sample_on, lang_on) =
        crate::strings::with_locale("en", || system_test_playback_request(&prefs));
    assert_eq!(lang_on, None);
    let expected_on = rune_theme_codenomad::catalogue::message(
        crate::strings::system_locale(),
        "settings.speech.testPlayback.sample",
    )
    .unwrap();
    assert_eq!(sample_on, expected_on);
}
