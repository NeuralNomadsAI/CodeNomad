//! Draft form state and confirmed-save reconciliation for Preferences → Voice.
use codenomad_client::settings::speech::{
    SpeechDirectionDraft, SpeechDraft, SpeechKeyWrite, SpeechPlaybackMode, SpeechSettings,
    SpeechTtsFormat, js_trim,
};
use rune::TextEdit;
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::settings) enum Direction {
    Shared,
    Stt,
    Tts,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::settings) enum TextField {
    TtsVoice,
    SharedBaseUrl,
    SttModel,
    TtsModel,
    SttBaseUrl,
    SttModelDir,
    TtsBaseUrl,
    TtsModelDir,
}

#[derive(Default)]
pub(in crate::settings) struct TextDraft {
    baseline: String,
    edited: bool,
    /// Displayed URL captured when an API key was entered beside it (prevents SSE re-pairing).
    pinned: Option<String>,
    pub(in crate::settings) edit: TextEdit,
}

impl TextDraft {
    fn sync(&mut self, value: &str) {
        if !self.edited
            && self.pinned.is_none()
            && self.edit.text == self.baseline
            && self.baseline != value
        {
            self.baseline = value.to_owned();
            self.edit = TextEdit::new(value);
        }
    }

    fn reset(&mut self, value: &str) {
        self.baseline = value.to_owned();
        self.edited = false;
        self.pinned = None;
        self.edit = TextEdit::new(value);
    }

    fn on_explicit_edit(&mut self) {
        self.edited = self.edit.text != self.baseline;
        if self.pinned.is_some() {
            self.pinned = Some(self.edit.text.clone());
        }
    }

    fn pin_current(&mut self) {
        if self.pinned.is_none() {
            self.pinned = Some(self.edit.text.clone());
        }
    }

    fn clear_implicit_pin(&mut self) {
        self.pinned = None;
    }

    fn explicit_draft_value(&self) -> Option<String> {
        (self.edited || self.edit.text != self.baseline).then(|| self.edit.text.clone())
    }

    fn captured_url_for_key(&self) -> String {
        if self.edited || self.edit.text != self.baseline {
            self.edit.text.clone()
        } else {
            self.pinned
                .clone()
                .unwrap_or_else(|| self.edit.text.clone())
        }
    }
}

#[derive(Default)]
pub(in crate::settings) struct KeyDraft {
    pub(in crate::settings) edit: TextEdit,
    pub(in crate::settings) clear_key: bool,
}

impl KeyDraft {
    fn reset(&mut self) {
        self.edit = TextEdit::default();
        self.clear_key = false;
    }
}

#[derive(Clone)]
struct SubmittedDirection {
    api_key: String,
    clear_key: bool,
    base_url: String,
    model: Option<String>,
}

#[derive(Clone, Default)]
pub(super) struct SubmittedDraft {
    playback_mode: Option<SpeechPlaybackMode>,
    tts_format: Option<SpeechTtsFormat>,
    tts_voice: Option<String>,
    separate_providers: Option<bool>,
    shared_credentials: Option<SubmittedDirection>,
    stt_model: Option<String>,
    tts_model: Option<String>,
    stt: Option<SubmittedDirection>,
    tts: Option<SubmittedDirection>,
}

#[derive(Default)]
pub(in crate::settings) struct Drafts {
    pub(in crate::settings) separate_providers: Option<bool>,
    pub(in crate::settings) playback_mode: Option<SpeechPlaybackMode>,
    pub(in crate::settings) tts_format: Option<SpeechTtsFormat>,
    pub(in crate::settings) tts_voice: TextDraft,
    pub(in crate::settings) shared_key: KeyDraft,
    pub(in crate::settings) shared_base_url: TextDraft,
    pub(in crate::settings) stt_model: TextDraft,
    pub(in crate::settings) tts_model: TextDraft,
    pub(in crate::settings) stt_key: KeyDraft,
    pub(in crate::settings) stt_base_url: TextDraft,
    pub(in crate::settings) stt_model_dir: TextDraft,
    pub(in crate::settings) tts_key: KeyDraft,
    pub(in crate::settings) tts_base_url: TextDraft,
    pub(in crate::settings) tts_model_dir: TextDraft,
}

impl Drafts {
    pub(in crate::settings) fn clear_secrets(&mut self) {
        self.shared_key.reset();
        self.stt_key.reset();
        self.tts_key.reset();
        self.shared_base_url.clear_implicit_pin();
        self.stt_base_url.clear_implicit_pin();
        self.tts_base_url.clear_implicit_pin();
    }

    pub(in crate::settings) fn on_key_change(&mut self, dir: Direction) {
        let (key, url) = match dir {
            Direction::Shared => (&mut self.shared_key, &mut self.shared_base_url),
            Direction::Stt => (&mut self.stt_key, &mut self.stt_base_url),
            Direction::Tts => (&mut self.tts_key, &mut self.tts_base_url),
        };
        // Any real text change cancels a pending clear marker; focus alone never runs on_change.
        key.clear_key = false;
        if !js_trim(&key.edit.text).is_empty() {
            url.pin_current();
        } else {
            url.clear_implicit_pin();
        }
    }

    pub(in crate::settings) fn on_text_change(&mut self, field: TextField) {
        match field {
            TextField::TtsVoice => self.tts_voice.on_explicit_edit(),
            TextField::SharedBaseUrl => self.shared_base_url.on_explicit_edit(),
            TextField::SttModel => self.stt_model.on_explicit_edit(),
            TextField::TtsModel => self.tts_model.on_explicit_edit(),
            TextField::SttBaseUrl => self.stt_base_url.on_explicit_edit(),
            TextField::SttModelDir => self.stt_model_dir.on_explicit_edit(),
            TextField::TtsBaseUrl => self.tts_base_url.on_explicit_edit(),
            TextField::TtsModelDir => self.tts_model_dir.on_explicit_edit(),
        }
    }

    pub(super) fn sync_unedited(
        &mut self,
        saved: &SpeechSettings,
        capabilities_voice: Option<&str>,
    ) {
        let voice = capabilities_voice
            .map(js_trim)
            .filter(|v| !v.is_empty())
            .unwrap_or(saved.tts_voice.as_str());
        self.tts_voice.sync(voice);
        self.shared_base_url
            .sync(saved.base_url.as_deref().unwrap_or(""));
        self.stt_model.sync(&saved.stt_model);
        self.tts_model.sync(&saved.tts_model);
        self.stt_base_url
            .sync(saved.stt.base_url.as_deref().unwrap_or(""));
        self.stt_model_dir.sync(&saved.stt.model);
        self.tts_base_url
            .sync(saved.tts.base_url.as_deref().unwrap_or(""));
        self.tts_model_dir.sync(&saved.tts.model);
    }

    #[cfg(test)]
    pub(super) fn reset(&mut self, saved: &SpeechSettings, capabilities_voice: Option<&str>) {
        self.separate_providers = None;
        self.playback_mode = None;
        self.tts_format = None;
        self.shared_key.reset();
        self.stt_key.reset();
        self.tts_key.reset();
        let voice = capabilities_voice
            .map(js_trim)
            .filter(|v| !v.is_empty())
            .unwrap_or(saved.tts_voice.as_str());
        self.tts_voice.reset(voice);
        self.shared_base_url
            .reset(saved.base_url.as_deref().unwrap_or(""));
        self.stt_model.reset(&saved.stt_model);
        self.tts_model.reset(&saved.tts_model);
        self.stt_base_url
            .reset(saved.stt.base_url.as_deref().unwrap_or(""));
        self.stt_model_dir.reset(&saved.stt.model);
        self.tts_base_url
            .reset(saved.tts.base_url.as_deref().unwrap_or(""));
        self.tts_model_dir.reset(&saved.tts.model);
    }

    pub(super) fn capture_submitted(&self, patch: &Value) -> SubmittedDraft {
        let Some(map) = patch.get("speech").and_then(Value::as_object) else {
            return SubmittedDraft::default();
        };
        SubmittedDraft {
            playback_mode: map
                .contains_key("playbackMode")
                .then_some(self.playback_mode)
                .flatten(),
            tts_format: map
                .contains_key("ttsFormat")
                .then_some(self.tts_format)
                .flatten(),
            tts_voice: map
                .contains_key("ttsVoice")
                .then(|| self.tts_voice.edit.text.clone()),
            separate_providers: map
                .contains_key("separateProviders")
                .then_some(self.separate_providers)
                .flatten(),
            shared_credentials: (map.contains_key("apiKey") || map.contains_key("baseUrl")).then(
                || SubmittedDirection {
                    api_key: self.shared_key.edit.text.clone(),
                    clear_key: self.shared_key.clear_key,
                    base_url: self.shared_base_url.edit.text.clone(),
                    model: None,
                },
            ),
            stt_model: map
                .contains_key("sttModel")
                .then(|| self.stt_model.edit.text.clone()),
            tts_model: map
                .contains_key("ttsModel")
                .then(|| self.tts_model.edit.text.clone()),
            stt: map.contains_key("stt").then(|| SubmittedDirection {
                api_key: self.stt_key.edit.text.clone(),
                clear_key: self.stt_key.clear_key,
                base_url: self.stt_base_url.edit.text.clone(),
                model: Some(self.stt_model_dir.edit.text.clone()),
            }),
            tts: map.contains_key("tts").then(|| SubmittedDirection {
                api_key: self.tts_key.edit.text.clone(),
                clear_key: self.tts_key.clear_key,
                base_url: self.tts_base_url.edit.text.clone(),
                model: Some(self.tts_model_dir.edit.text.clone()),
            }),
        }
    }

    /// Reset only the draft fields that were actually submitted in `submitted` and have not
    /// changed locally since clicking Save; leave untouched/hidden drafts intact.
    pub(super) fn reconcile_confirmed_save(
        &mut self,
        submitted: &SubmittedDraft,
        saved: &SpeechSettings,
    ) {
        if submitted.playback_mode.is_some() && self.playback_mode == submitted.playback_mode {
            self.playback_mode = None;
        }
        if submitted.tts_format.is_some() && self.tts_format == submitted.tts_format {
            self.tts_format = None;
        }
        if submitted.tts_voice.as_deref() == Some(self.tts_voice.edit.text.as_str()) {
            self.tts_voice.reset(&saved.tts_voice);
        }
        if submitted.separate_providers.is_some()
            && self.separate_providers == submitted.separate_providers
        {
            self.separate_providers = None;
        }
        if let Some(sub) = &submitted.shared_credentials {
            if self.shared_key.edit.text == sub.api_key
                && self.shared_key.clear_key == sub.clear_key
            {
                self.shared_key.reset();
            }
            if self.shared_base_url.edit.text == sub.base_url {
                self.shared_base_url
                    .reset(saved.base_url.as_deref().unwrap_or(""));
            }
        }
        if submitted.stt_model.as_deref() == Some(self.stt_model.edit.text.as_str()) {
            self.stt_model.reset(&saved.stt_model);
        }
        if submitted.tts_model.as_deref() == Some(self.tts_model.edit.text.as_str()) {
            self.tts_model.reset(&saved.tts_model);
        }
        if let Some(sub) = &submitted.stt {
            if self.stt_key.edit.text == sub.api_key && self.stt_key.clear_key == sub.clear_key {
                self.stt_key.reset();
            }
            if self.stt_base_url.edit.text == sub.base_url {
                self.stt_base_url
                    .reset(saved.stt.base_url.as_deref().unwrap_or(""));
            }
            if sub.model.as_deref() == Some(self.stt_model_dir.edit.text.as_str()) {
                self.stt_model_dir.reset(&saved.stt.model);
            }
        }
        if let Some(sub) = &submitted.tts {
            if self.tts_key.edit.text == sub.api_key && self.tts_key.clear_key == sub.clear_key {
                self.tts_key.reset();
            }
            if self.tts_base_url.edit.text == sub.base_url {
                self.tts_base_url
                    .reset(saved.tts.base_url.as_deref().unwrap_or(""));
            }
            if sub.model.as_deref() == Some(self.tts_model_dir.edit.text.as_str()) {
                self.tts_model_dir.reset(&saved.tts.model);
            }
        }
        self.sync_unedited(saved, None);
    }

    fn key_write(key: &KeyDraft, url: &TextDraft) -> Option<SpeechKeyWrite> {
        (!js_trim(&key.edit.text).is_empty()).then(|| SpeechKeyWrite {
            api_key: key.edit.text.clone(),
            base_url: url.captured_url_for_key(),
        })
    }

    pub(super) fn to_speech_draft(&self) -> SpeechDraft {
        let shared_key_write = Self::key_write(&self.shared_key, &self.shared_base_url);
        let stt_key_write = Self::key_write(&self.stt_key, &self.stt_base_url);
        let tts_key_write = Self::key_write(&self.tts_key, &self.tts_base_url);
        SpeechDraft {
            separate_providers: self.separate_providers,
            shared_clear_key: self.shared_key.clear_key && shared_key_write.is_none(),
            shared_key_write,
            shared_base_url: self.shared_base_url.explicit_draft_value(),
            stt_model: self.stt_model.explicit_draft_value(),
            tts_model: self.tts_model.explicit_draft_value(),
            tts_voice: self.tts_voice.explicit_draft_value(),
            playback_mode: self.playback_mode,
            tts_format: self.tts_format,
            stt: SpeechDirectionDraft {
                clear_key: self.stt_key.clear_key && stt_key_write.is_none(),
                key_write: stt_key_write,
                base_url: self.stt_base_url.explicit_draft_value(),
                model: self.stt_model_dir.explicit_draft_value(),
            },
            tts: SpeechDirectionDraft {
                clear_key: self.tts_key.clear_key && tts_key_write.is_none(),
                key_write: tts_key_write,
                base_url: self.tts_base_url.explicit_draft_value(),
                model: self.tts_model_dir.explicit_draft_value(),
            },
        }
    }
}
