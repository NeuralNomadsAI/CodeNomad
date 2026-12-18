//! Conversation engine polling, switching, retry, and provider save lifecycle.
use super::{
    EngineReply, VoiceConversation,
    storage::{
        current_origin, engine_change_epoch, note_engine_changed, read_local_conversation_engine,
        write_local_conversation_engine,
    },
};
use crate::{
    platform,
    settings::preferences::{Owner, Preferences},
};
use codenomad_client::{
    bounded,
    settings::speech::{
        SpeechCapabilities, VoiceConversationEngine, build_voice_conversation_patch,
        normalize_voice_conversation_config, read_desktop_voice_conversation_engine,
        set_desktop_voice_conversation_engine,
    },
};
use rune::Waker;

impl VoiceConversation {
    pub(super) fn poll_local_engine(
        &mut self,
        epoch: u64,
        read: impl FnOnce(&str) -> VoiceConversationEngine,
    ) -> bool {
        if self.engine_loaded && self.local_engine_epoch == epoch {
            return false;
        }
        self.local_engine_epoch = epoch;
        if let Some(origin) = self.scope_origin.as_deref() {
            self.engine = read(origin);
        }
        self.engine_loaded = true;
        true
    }

    pub(in crate::settings::speech) fn poll(
        &mut self,
        prefs: &Preferences,
        caps: Option<&SpeechCapabilities>,
        wake: &Waker,
        active: bool,
    ) -> bool {
        let mut changed = false;
        if let Some(rx) = &self.flight {
            match rx.try_recv() {
                Ok(EngineReply::Loaded(Some(engine))) => {
                    self.flight = None;
                    self.engine = engine;
                    self.engine_loaded = true;
                    self.engine_read_failed = false;
                    #[cfg(mobile)]
                    {
                        self.unconfirmed_engine = false;
                    }
                    changed = true;
                }
                Ok(EngineReply::Loaded(None)) => {
                    self.flight = None;
                    self.engine_read_failed = true;
                    changed = true;
                }
                Ok(EngineReply::Saved(Some(engine))) => {
                    self.flight = None;
                    self.changing_engine = false;
                    #[cfg(mobile)]
                    {
                        self.unconfirmed_engine = false;
                    }
                    self.engine = engine;
                    self.engine_loaded = true;
                    self.engine_save_failed = false;
                    changed = true;
                }
                Ok(EngineReply::Saved(None)) => {
                    self.flight = None;
                    self.changing_engine = false;
                    #[cfg(mobile)]
                    {
                        self.unconfirmed_engine = true;
                    }
                    self.engine_save_failed = true;
                    changed = true;
                }
                Err(codenomad_client::TryRecvError::Closed) => {
                    self.flight = None;
                    #[cfg(mobile)]
                    if self.changing_engine {
                        self.unconfirmed_engine = true;
                    }
                    self.changing_engine = false;
                    changed = true;
                }
                Err(codenomad_client::TryRecvError::Empty) => {}
            }
        }
        if !active {
            return changed;
        }
        let origin = current_origin(prefs);
        if self.scope_origin.as_deref() != origin.as_deref() {
            self.scope_origin = origin;
            self.engine = VoiceConversationEngine::Classic;
            self.engine_loaded = false;
            self.engine_read_failed = false;
            self.engine_save_failed = false;
            self.changing_engine = false;
            self.flight = None;
            changed = true;
        }
        let Some(caps) = caps else {
            return changed;
        };
        let desktop_engine =
            !cfg!(target_arch = "wasm32") && caps.desktop_voice_conversation_engine;
        if !desktop_engine {
            changed |=
                self.poll_local_engine(engine_change_epoch(), read_local_conversation_engine);
            return changed;
        }
        if !self.engine_loaded
            && !self.engine_read_failed
            && self.flight.is_none()
            && let Some(backend) = prefs.backend.clone().filter(|_| prefs.can_retry())
        {
            let (tx, rx) = bounded(1);
            self.flight = Some(rx);
            let wake = wake.clone();
            platform::spawn(async move {
                let engine = read_desktop_voice_conversation_engine(&backend).await;
                let _ = tx.send(EngineReply::Loaded(engine.ok().flatten())).await;
                wake();
            });
            changed = true;
        }
        changed
    }

    pub(in crate::settings::speech) fn change_engine(
        &mut self,
        engine: VoiceConversationEngine,
        prefs: &Preferences,
        caps: Option<&SpeechCapabilities>,
        wake: Option<&Waker>,
    ) {
        if self.changing_engine || engine == self.engine {
            return;
        }
        let supported = caps.is_some_and(|c| c.voice_conversation.is_some());
        if engine != VoiceConversationEngine::Classic && !supported {
            return;
        }
        self.engine_save_failed = false;
        self.save_failed = false;
        let desktop_engine = !cfg!(target_arch = "wasm32")
            && caps.is_some_and(|c| c.desktop_voice_conversation_engine);
        if desktop_engine {
            let Some(backend) = prefs.backend.clone().filter(|_| prefs.can_retry()) else {
                return;
            };
            #[cfg(mobile)]
            let marker_gen = platform::storage::android_startup_generation();
            return self.start_engine_save(wake, async move {
                #[cfg(mobile)]
                if platform::storage::persist_unconfirmed_preference_writes(marker_gen)
                    .await
                    .is_err()
                {
                    return None;
                }
                set_desktop_voice_conversation_engine(&backend, engine).await
            });
        }
        if let Some(origin) = current_origin(prefs) {
            #[cfg(not(target_arch = "wasm32"))]
            return self.start_engine_save(wake, async move {
                tokio::task::spawn_blocking(move || {
                    write_local_conversation_engine(&origin, engine)
                })
                .await
                .unwrap_or(false)
                .then_some(engine)
            });
            #[cfg(target_arch = "wasm32")]
            if !write_local_conversation_engine(&origin, engine) {
                self.engine_save_failed = true;
                return;
            }
        }
        self.engine = engine;
        self.engine_loaded = true;
        note_engine_changed();
    }

    fn start_engine_save(
        &mut self,
        wake: Option<&Waker>,
        save: impl Future<Output = Option<VoiceConversationEngine>> + platform::TaskBound + 'static,
    ) {
        let (tx, rx) = bounded(1);
        self.flight = Some(rx);
        self.changing_engine = true;
        let wake = wake.cloned();
        platform::spawn(async move {
            let saved = save.await;
            if saved.is_some() {
                note_engine_changed();
            }
            let _ = tx.send(EngineReply::Saved(saved)).await;
            if let Some(wake) = wake {
                wake();
            }
        });
    }

    pub(in crate::settings::speech) fn retry(&mut self) {
        if self.changing_engine {
            return;
        }
        self.engine_read_failed = false;
        self.engine_save_failed = false;
        self.engine_loaded = false;
        self.flight = None;
    }

    pub(in crate::settings::speech) fn save(
        &mut self,
        prefs: &mut Preferences,
        wake: Option<&Waker>,
    ) {
        let Some(provider) = self.engine.provider() else {
            return;
        };
        let saved_config = normalize_voice_conversation_config(prefs.saved(Owner::Server));
        let submitted = self.draft(provider).to_draft();
        let Some(patch) =
            build_voice_conversation_patch(provider, saved_config.provider(provider), &submitted)
        else {
            return;
        };
        let Some(wake) = wake
            .cloned()
            .or_else(|| prefs.window_wake.clone())
            .or_else(|| prefs.main_wake.clone())
        else {
            return;
        };
        self.save_failed = false;
        if prefs.start_speech_save(patch, &wake) {
            self.pending_save = Some((provider, submitted));
        }
    }
}
