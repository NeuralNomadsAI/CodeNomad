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

use super::voice::VoiceDraft;
use codenomad_client::{
    Receiver,
    settings::speech::{SpeechCapabilities, VoiceConversationEngine},
};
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
    pub(in crate::settings) voice: VoiceDraft,
}

impl VoiceConversation {
    #[cfg(mobile)]
    pub(super) fn has_unresolved_write(&self) -> bool {
        self.changing_engine || self.unconfirmed_engine
    }

    pub(super) fn sync_voice(&mut self, caps: &SpeechCapabilities) {
        let provider = self
            .engine
            .provider()
            .and_then(|engine| caps.sound_provider(engine.sound_provider()));
        match provider {
            Some(provider) => self.voice.sync(
                &provider.id,
                provider.live_voice.as_deref().unwrap_or_default(),
            ),
            None => self.voice = Default::default(),
        }
    }
}
