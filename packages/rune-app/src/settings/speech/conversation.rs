//! Preferences → Voice → Conversation card (Gemini Live / OpenAI Realtime).
mod runtime;
mod storage;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
mod view;

pub(crate) use storage::{
    engine_change_epoch, has_local_live_voice_consent, read_local_conversation_engine,
    remember_local_live_voice_consent,
};

use codenomad_client::{
    Receiver,
    settings::speech::{
        VoiceConversationConfig, VoiceConversationDraft, VoiceConversationEngine,
        VoiceConversationProvider, js_trim,
    },
};
use rune::TextEdit;

#[derive(Default)]
struct ProviderDraft {
    api_key: TextEdit,
    clear_key: bool,
    model: TextEdit,
    model_edited: bool,
    model_baseline: String,
    voice: TextEdit,
    voice_edited: bool,
    voice_baseline: String,
}

impl ProviderDraft {
    fn sync(&mut self, model: &str, voice: &str) {
        if !self.model_edited
            && self.model.text == self.model_baseline
            && self.model_baseline != model
        {
            self.model_baseline = model.to_owned();
            self.model = TextEdit::new(model);
        }
        if !self.voice_edited
            && self.voice.text == self.voice_baseline
            && self.voice_baseline != voice
        {
            self.voice_baseline = voice.to_owned();
            self.voice = TextEdit::new(voice);
        }
    }

    fn confirm(&mut self, submitted: &VoiceConversationDraft, model: &str, voice: &str) {
        let current = self.to_draft();
        if current.api_key == submitted.api_key {
            self.clear_secrets();
        }
        if current.model == submitted.model {
            self.model_baseline = model.to_owned();
            self.model_edited = false;
            self.model = TextEdit::new(model);
        }
        if current.voice == submitted.voice {
            self.voice_baseline = voice.to_owned();
            self.voice_edited = false;
            self.voice = TextEdit::new(voice);
        }
    }

    fn clear_secrets(&mut self) {
        self.api_key = TextEdit::default();
        self.clear_key = false;
    }

    fn to_draft(&self) -> VoiceConversationDraft {
        let api_key = if self.clear_key {
            Some(None)
        } else if !js_trim(&self.api_key.text).is_empty() {
            Some(Some(self.api_key.text.clone()))
        } else {
            None
        };
        VoiceConversationDraft {
            api_key,
            model: (self.model_edited || self.model.text != self.model_baseline)
                .then(|| self.model.text.clone()),
            voice: (self.voice_edited || self.voice.text != self.voice_baseline)
                .then(|| self.voice.text.clone()),
        }
    }
}

enum EngineReply {
    Loaded(Option<VoiceConversationEngine>),
    Saved(Option<VoiceConversationEngine>),
}

#[derive(Default)]
pub(in crate::settings) struct VoiceConversation {
    pub(super) engine: VoiceConversationEngine,
    engine_loaded: bool,
    local_engine_epoch: u64,
    engine_read_failed: bool,
    engine_save_failed: bool,
    changing_engine: bool,
    #[cfg(mobile)]
    unconfirmed_engine: bool,
    scope_origin: Option<String>,
    flight: Option<Receiver<EngineReply>>,
    gemini: ProviderDraft,
    openai: ProviderDraft,
    pending_save: Option<(VoiceConversationProvider, VoiceConversationDraft)>,
    save_failed: bool,
}

impl VoiceConversation {
    #[cfg(mobile)]
    pub(super) fn has_unresolved_write(&self) -> bool {
        self.changing_engine || self.unconfirmed_engine
    }
    pub(super) fn clear_secrets(&mut self) {
        self.pending_save = None;
        self.gemini.clear_secrets();
        self.openai.clear_secrets();
    }

    fn draft(&self, provider: VoiceConversationProvider) -> &ProviderDraft {
        match provider {
            VoiceConversationProvider::GeminiLive => &self.gemini,
            VoiceConversationProvider::OpenAiRealtime => &self.openai,
        }
    }

    fn draft_mut(&mut self, provider: VoiceConversationProvider) -> &mut ProviderDraft {
        match provider {
            VoiceConversationProvider::GeminiLive => &mut self.gemini,
            VoiceConversationProvider::OpenAiRealtime => &mut self.openai,
        }
    }

    pub(super) fn sync_config(&mut self, config: &VoiceConversationConfig, saved_just_now: bool) {
        let confirmed = if saved_just_now {
            self.pending_save.take()
        } else {
            None
        };
        for provider in [
            VoiceConversationProvider::GeminiLive,
            VoiceConversationProvider::OpenAiRealtime,
        ] {
            let saved = config.provider(provider);
            let model = saved.model.as_deref().unwrap_or("");
            let voice = saved.voice.as_deref().unwrap_or("");
            if let Some((sent, submitted)) = &confirmed
                && *sent == provider
            {
                self.save_failed = false;
                self.draft_mut(provider).confirm(submitted, model, voice);
            } else {
                self.draft_mut(provider).sync(model, voice);
            }
        }
    }

    pub(super) fn note_save_failed(&mut self) {
        if self.pending_save.take().is_some() {
            self.save_failed = true;
        }
    }
}
