//! Preferences → Voice → Conversation card (Gemini Live / OpenAI Realtime, `PR27`).
use super::{CapState, Picker, Speech};
use crate::{
    platform,
    settings::preferences::{Owner, Preferences},
    strings::t,
};
use codenomad_client::{
    Receiver, bounded,
    settings::speech::{
        SpeechCapabilities, SpeechPlaybackSupport, VoiceConversationConfig, VoiceConversationDraft,
        VoiceConversationEngine, VoiceConversationProvider, build_voice_conversation_patch,
        js_trim, normalize_speech_settings, normalize_voice_conversation_config,
        read_desktop_voice_conversation_engine, set_desktop_voice_conversation_engine,
        speech_playback_support,
    },
};
use std::sync::atomic::{AtomicU64, Ordering};

static ENGINE_CHANGE_EPOCH: AtomicU64 = AtomicU64::new(0);

pub(crate) fn engine_change_epoch() -> u64 {
    ENGINE_CHANGE_EPOCH.load(Ordering::Acquire)
}

fn note_engine_changed() {
    ENGINE_CHANGE_EPOCH.fetch_add(1, Ordering::AcqRel);
}
use rune::{El, TextEdit, Waker, col, text};
use rune_theme_codenomad::{
    Space, TextRole, field_kit,
    layout::{self, Layout},
    settings as chrome,
};
use std::{cell::RefCell, rc::Rc};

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

    fn reset(&mut self, model: &str, voice: &str) {
        self.api_key = TextEdit::default();
        self.clear_key = false;
        self.model_baseline = model.to_owned();
        self.model_edited = false;
        self.model = TextEdit::new(model);
        self.voice_baseline = voice.to_owned();
        self.voice_edited = false;
        self.voice = TextEdit::new(voice);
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
    engine_read_failed: bool,
    engine_save_failed: bool,
    changing_engine: bool,
    #[cfg(target_os = "android")]
    unconfirmed_engine: bool,
    scope_origin: Option<String>,
    flight: Option<Receiver<EngineReply>>,
    gemini: ProviderDraft,
    openai: ProviderDraft,
    pending_save: bool,
    save_failed: bool,
}

impl VoiceConversation {
    #[cfg(target_os = "android")]
    pub(super) fn has_unresolved_write(&self) -> bool {
        self.changing_engine || self.unconfirmed_engine
    }
    pub(super) fn clear_secrets(&mut self) {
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
        let g_model = config.gemini_live.model.as_deref().unwrap_or("");
        let g_voice = config.gemini_live.voice.as_deref().unwrap_or("");
        let o_model = config.openai_realtime.model.as_deref().unwrap_or("");
        let o_voice = config.openai_realtime.voice.as_deref().unwrap_or("");
        if saved_just_now && self.pending_save {
            self.pending_save = false;
            self.save_failed = false;
            self.gemini.reset(g_model, g_voice);
            self.openai.reset(o_model, o_voice);
        } else {
            self.gemini.sync(g_model, g_voice);
            self.openai.sync(o_model, o_voice);
        }
    }

    pub(super) fn note_save_failed(&mut self) {
        if self.pending_save {
            self.pending_save = false;
            self.save_failed = true;
        }
    }

    pub(super) fn poll(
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
                    #[cfg(target_os = "android")]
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
                    #[cfg(target_os = "android")]
                    {
                        self.unconfirmed_engine = false;
                    }
                    self.engine = engine;
                    self.engine_loaded = true;
                    self.engine_save_failed = false;
                    note_engine_changed();
                    changed = true;
                }
                Ok(EngineReply::Saved(None)) => {
                    self.flight = None;
                    self.changing_engine = false;
                    #[cfg(target_os = "android")]
                    {
                        self.unconfirmed_engine = true;
                    }
                    self.engine_save_failed = true;
                    changed = true;
                }
                Err(codenomad_client::TryRecvError::Closed) => {
                    self.flight = None;
                    #[cfg(target_os = "android")]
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
            self.scope_origin = origin.clone();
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
            if !self.engine_loaded {
                if let Some(origin) = origin.as_deref() {
                    self.engine = read_local_conversation_engine(origin);
                }
                self.engine_loaded = true;
                changed = true;
            }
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
                let _ = tx.send(EngineReply::Loaded(engine)).await;
                wake();
            });
            changed = true;
        }
        changed
    }

    pub(super) fn change_engine(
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
        if !desktop_engine {
            if let Some(origin) = current_origin(prefs) {
                if write_local_conversation_engine(&origin, engine) {
                    self.engine = engine;
                    self.engine_loaded = true;
                    note_engine_changed();
                } else {
                    self.engine_save_failed = true;
                }
            } else {
                self.engine = engine;
                self.engine_loaded = true;
                note_engine_changed();
            }
            return;
        }
        let Some(backend) = prefs.backend.clone().filter(|_| prefs.can_retry()) else {
            return;
        };
        let (tx, rx) = bounded(1);
        self.flight = Some(rx);
        self.changing_engine = true;
        let wake = wake.cloned();
        #[cfg(target_os = "android")]
        let marker_gen = crate::platform::storage::android_startup_generation();
        platform::spawn(async move {
            #[cfg(target_os = "android")]
            let saved =
                if crate::platform::storage::persist_unconfirmed_preference_writes(marker_gen)
                    .await
                    .is_err()
                {
                    None
                } else {
                    set_desktop_voice_conversation_engine(&backend, engine).await
                };
            #[cfg(not(target_os = "android"))]
            let saved = set_desktop_voice_conversation_engine(&backend, engine).await;
            let _ = tx.send(EngineReply::Saved(saved)).await;
            if let Some(wake) = wake {
                wake();
            }
        });
    }

    pub(super) fn retry(&mut self) {
        self.engine_read_failed = false;
        self.engine_save_failed = false;
        self.engine_loaded = false;
        self.flight = None;
    }

    pub(super) fn save(&mut self, prefs: &mut Preferences, wake: Option<&Waker>) {
        let Some(provider) = self.engine.provider() else {
            return;
        };
        let saved_config = normalize_voice_conversation_config(prefs.saved(Owner::Server));
        let Some(patch) = build_voice_conversation_patch(
            provider,
            saved_config.provider(provider),
            &self.draft(provider).to_draft(),
        ) else {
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
            self.pending_save = true;
        }
    }

    pub(super) fn view<S: 'static>(
        &self,
        speech: &Speech,
        shared: &Rc<RefCell<Preferences>>,
        prefs: &Preferences,
        active: bool,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> &mut Speech,
    ) -> El {
        let caps = speech.loaded_capabilities();
        let supported = caps.is_some_and(|c| c.voice_conversation.is_some());
        let server_loaded = prefs.saved(Owner::Server).is_some();
        let server_failed = prefs.speech_server_failed();
        let unavailable = self.engine_read_failed || speech.cap_failed() || server_failed;
        let saving = prefs.speech.saving();
        let config = normalize_voice_conversation_config(prefs.saved(Owner::Server));

        let speech_saved = normalize_speech_settings(prefs.saved(Owner::Server));
        let status = if cfg!(target_os = "android") {
            t("settings.voice.android.unavailable")
        } else if unavailable {
            t("settings.voice.conversation.loadError")
        } else if !self.engine_loaded || speech.cap_state() == CapState::Loading {
            t("settings.speech.status.loading")
        } else if let Some(provider) = self.engine.provider() {
            if !supported {
                t("settings.voice.conversation.unsupported")
            } else if !server_loaded {
                t("settings.speech.status.loading")
            } else {
                let pcfg = config.provider(provider);
                if !pcfg.has_api_key {
                    t("settings.voice.conversation.keyMissing")
                } else if pcfg.model.is_none() {
                    t("settings.voice.conversation.modelMissing")
                } else if !caps
                    .and_then(|c| c.voice_conversation)
                    .is_some_and(|vc| vc.provider(provider).configured)
                {
                    t("settings.voice.notConfigured")
                } else if !platform::speech::live_audio::live_audio_available() {
                    t("voice.command.device")
                } else {
                    let has_consent = caps.is_some_and(|c| {
                        if !cfg!(target_arch = "wasm32") && c.desktop_voice_conversation_engine {
                            c.has_desktop_live_voice_consent(self.engine)
                        } else {
                            current_origin(prefs).is_some_and(|origin| {
                                has_local_live_voice_consent(&origin, self.engine)
                            })
                        }
                    });
                    if has_consent {
                        t("settings.voice.ready")
                    } else {
                        t("settings.voice.conversation.confirmationRequired")
                    }
                }
            }
        } else {
            match caps {
                None => t("settings.speech.status.loading"),
                Some(c)
                    if !c.available
                        || !c.tts_configured
                        || !c.supports_tts
                        || !platform::speech::playback_available() =>
                {
                    t("voice.command.setupPlayback")
                }
                Some(c) => {
                    if speech_playback_support(
                        speech_saved.playback_mode,
                        speech_saved.tts_format,
                        c,
                    ) == SpeechPlaybackSupport::Available
                    {
                        t("settings.voice.ready")
                    } else {
                        t("voice.command.unsupportedFormat")
                    }
                }
            }
        };

        let engine_labels = VoiceConversationEngine::ALL.map(|e| t(e.label_key()));
        let disabled_opts = [false, !supported, !supported];
        let engine_idx = VoiceConversationEngine::ALL
            .iter()
            .position(|e| *e == self.engine)
            .unwrap_or(0);
        let engine_disabled =
            !active || !self.engine_loaded || unavailable || self.changing_engine || saving;
        let engine_shared = shared.clone();
        let engine_picker = chrome::build_stacked_picker(
            chrome::picker(
                "speech-conversation-engine",
                t("settings.voice.conversation.engine"),
                &engine_labels,
            )
            .current(Some(engine_labels[engine_idx]))
            .disabled(engine_disabled)
            .disabled_options(&disabled_opts)
            .open(speech.open_picker == Some(Picker::ConversationEngine) && !engine_disabled)
            .on_toggle(move |s: &mut S| {
                let sp = access(s);
                sp.open_picker = (sp.open_picker != Some(Picker::ConversationEngine))
                    .then_some(Picker::ConversationEngine);
            })
            .on_close(move |s: &mut S| access(s).open_picker = None)
            .on_choose(move |s: &mut S, chosen, _| {
                let sp = access(s);
                sp.open_picker = None;
                if let Some(idx) = engine_labels.iter().position(|lbl| *lbl == chosen) {
                    let next = VoiceConversationEngine::ALL[idx];
                    let wake = sp.wake.clone();
                    let caps_clone = sp.cached_caps.clone();
                    sp.conversation.change_engine(
                        next,
                        &engine_shared.borrow(),
                        caps_clone.as_ref(),
                        wake.as_ref(),
                    );
                }
            }),
            layers,
        );

        let mut card = col()
            .key("voice-conversation")
            .role("region")
            .label(t("settings.voice.conversation.title"))
            .full_width()
            .separate(Space::Sm)
            .child(chrome::card_header(
                t("settings.voice.conversation.title"),
                Some(status),
            ))
            .child(chrome::picker_row(
                t("settings.voice.conversation.engine"),
                None,
                engine_picker,
            ));

        if unavailable {
            let retry_shared = shared.clone();
            card = card.child(
                layout::action_row().child(
                    chrome::secondary_action(
                        t("settings.voice.retry"),
                        !active || !prefs.can_retry(),
                        move |s: &mut S| {
                            let sp = access(s);
                            sp.conversation.retry();
                            sp.request_retry(&mut retry_shared.borrow_mut());
                        },
                    )
                    .key("speech-conversation-retry"),
                ),
            );
        } else if self.engine_save_failed {
            card = card.child(
                text(t("settings.voice.conversation.saveError"))
                    .text_role(TextRole::Small)
                    .role("alert")
                    .wrap(),
            );
        }

        if let Some(provider) = self.engine.provider()
            && supported
        {
            let pcfg = config.provider(provider);
            let draft = self.draft(provider);
            let edit_disabled =
                !active || saving || self.changing_engine || !server_loaded || unavailable;
            let key_placeholder = (pcfg.has_api_key && !draft.clear_key)
                .then(|| t("settings.voice.conversation.keySaved"));
            let key_field = if let Some(ph) = key_placeholder {
                layout::hinted_field(&draft.api_key, ph)
            } else {
                layout::literal_field(&draft.api_key)
            }
            .label(t("settings.speech.apiKey.title"))
            .secure()
            .revealed(false)
            .autofill(rune::Autofill::Off)
            .disabled(edit_disabled)
            .on_edit(move |s: &mut S| &mut access(s).conversation.draft_mut(provider).api_key)
            .on_change(move |s: &mut S, _| {
                access(s).conversation.draft_mut(provider).clear_key = false;
            });
            let key_el = key_field
                .build(&field_kit(layout::dark()))
                .key("speech-conversation-api-key");

            let model_el = layout::literal_field(&draft.model)
                .label(t("settings.voice.conversation.model"))
                .disabled(edit_disabled)
                .on_edit(move |s: &mut S| &mut access(s).conversation.draft_mut(provider).model)
                .on_change(move |s: &mut S, _| {
                    access(s).conversation.draft_mut(provider).model_edited = true;
                })
                .build(&field_kit(layout::dark()))
                .key("speech-conversation-model");

            let voice_el = layout::literal_field(&draft.voice)
                .label(t("settings.voice.conversation.voice"))
                .disabled(edit_disabled)
                .on_edit(move |s: &mut S| &mut access(s).conversation.draft_mut(provider).voice)
                .on_change(move |s: &mut S, _| {
                    access(s).conversation.draft_mut(provider).voice_edited = true;
                })
                .build(&field_kit(layout::dark()))
                .key("speech-conversation-voice");

            let mut fields = col()
                .full_width()
                .separate(Space::Xs)
                .child(chrome::field_row(
                    t("settings.speech.apiKey.title"),
                    None,
                    key_el,
                ));

            if pcfg.has_api_key && js_trim(&draft.api_key.text).is_empty() {
                if draft.clear_key {
                    fields = fields.child(
                        chrome::end_aligned_actions().child(
                            text(t("settings.speech.apiKey.clearPending"))
                                .text_role(TextRole::Small)
                                .role("status")
                                .wrap(),
                        ),
                    );
                } else {
                    fields = fields.child(
                        chrome::end_aligned_actions().child(
                            chrome::text_link_button(
                                t("settings.speech.apiKey.clearAction"),
                                edit_disabled,
                                move |s: &mut S, _| {
                                    access(s).conversation.draft_mut(provider).clear_key = true;
                                },
                            )
                            .key("speech-conversation-clear-key"),
                        ),
                    );
                }
            }

            fields = fields
                .child(chrome::field_row(
                    t("settings.voice.conversation.model"),
                    None,
                    model_el,
                ))
                .child(chrome::field_row(
                    t("settings.voice.conversation.voice"),
                    None,
                    voice_el,
                ));

            let dirty = build_voice_conversation_patch(provider, pcfg, &draft.to_draft()).is_some();
            let save_shared = shared.clone();
            let save_label = t(if saving && self.pending_save {
                "settings.speech.save.saving"
            } else {
                "settings.speech.save.action"
            });
            card = card.child(fields);
            if self.save_failed {
                card = card.child(
                    text(t("settings.voice.conversation.saveError"))
                        .text_role(TextRole::Small)
                        .role("alert")
                        .wrap(),
                );
            }
            card = card.child(
                chrome::trailing_action_row().child(
                    chrome::primary_action(
                        save_label,
                        !dirty || edit_disabled,
                        move |s: &mut S| {
                            let sp = access(s);
                            let wake = sp.wake.clone();
                            sp.conversation
                                .save(&mut save_shared.borrow_mut(), wake.as_ref());
                        },
                    )
                    .busy(saving && self.pending_save)
                    .key("speech-conversation-save"),
                ),
            );
        }

        chrome::card(card)
    }
}

fn current_origin(prefs: &Preferences) -> Option<String> {
    if let Some(backend) = prefs.backend.as_ref() {
        let base = backend.base.trim().trim_end_matches('/');
        if !base.is_empty() {
            return Some(base.to_owned());
        }
    }
    platform::web_origin().and_then(|origin| {
        let trimmed = origin.trim().trim_end_matches('/');
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    })
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn read_local_conversation_engine(origin: &str) -> VoiceConversationEngine {
    let key = format!("codenomad:voice-conversation-engine:{origin}");
    web_sys::window()
        .and_then(|w| w.local_storage().ok().flatten())
        .and_then(|storage| storage.get_item(&key).ok().flatten())
        .and_then(|raw| VoiceConversationEngine::parse(Some(&raw)))
        .unwrap_or(VoiceConversationEngine::Classic)
}

#[cfg(target_arch = "wasm32")]
fn write_local_conversation_engine(origin: &str, engine: VoiceConversationEngine) -> bool {
    let key = format!("codenomad:voice-conversation-engine:{origin}");
    web_sys::window()
        .and_then(|w| w.local_storage().ok().flatten())
        .is_some_and(|storage| storage.set_item(&key, engine.as_str()).is_ok())
}

#[cfg(target_arch = "wasm32")]
fn consent_storage_key(origin: &str, engine: VoiceConversationEngine) -> String {
    let tuple = serde_json::json!([
        origin,
        engine.as_str(),
        codenomad_client::speech::LIVE_VOICE_NOTICE_VERSION
    ]);
    format!("codenomad:live-voice-consent:{tuple}")
}

#[cfg(target_arch = "wasm32")]
fn can_persist_consent_in_browser() -> bool {
    // Match Legacy `live-voice-consent.ts`: remote macOS WebKit stores are shared across profiles.
    let Some(window) = web_sys::window() else {
        return false;
    };
    let ua = window.navigator().user_agent().unwrap_or_default();
    let is_mac = ua.contains("Macintosh");
    let is_webkit_safari = ua.contains("AppleWebKit") && !ua.contains("Chrome");
    let is_remote = window
        .location()
        .hostname()
        .ok()
        .is_some_and(|h| h != "127.0.0.1" && h != "localhost" && h != "::1");
    !(is_mac && is_webkit_safari && is_remote)
}

#[cfg(target_arch = "wasm32")]
static WEB_CONSENT_GRANTS: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashSet<String>>,
> = std::sync::OnceLock::new();

#[cfg(target_arch = "wasm32")]
pub(crate) fn has_local_live_voice_consent(origin: &str, engine: VoiceConversationEngine) -> bool {
    let key = consent_storage_key(origin, engine);
    if WEB_CONSENT_GRANTS
        .get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()))
        .lock()
        .map(|g| g.contains(&key))
        .unwrap_or(false)
    {
        return true;
    }
    if !can_persist_consent_in_browser() {
        return false;
    }
    web_sys::window()
        .and_then(|w| w.local_storage().ok().flatten())
        .and_then(|storage| storage.get_item(&key).ok().flatten())
        .is_some_and(|v| v == "accepted")
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn remember_local_live_voice_consent(origin: &str, engine: VoiceConversationEngine) {
    let key = consent_storage_key(origin, engine);
    if let Ok(mut g) = WEB_CONSENT_GRANTS
        .get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()))
        .lock()
    {
        g.insert(key.clone());
    }
    if can_persist_consent_in_browser()
        && let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten())
    {
        let _ = storage.set_item(&key, "accepted");
    }
}

/// Outside a desktop profile, Legacy `live-voice-consent.ts` keeps consent grants in memory
/// for the current window/process only — never persisting a shared file on disk.
#[cfg(not(target_arch = "wasm32"))]
static MEMORY_CONSENT_GRANTS: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashSet<(String, VoiceConversationEngine)>>,
> = std::sync::OnceLock::new();

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn has_local_live_voice_consent(origin: &str, engine: VoiceConversationEngine) -> bool {
    MEMORY_CONSENT_GRANTS
        .get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()))
        .lock()
        .map(|set| set.contains(&(origin.to_owned(), engine)))
        .unwrap_or(false)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn remember_local_live_voice_consent(origin: &str, engine: VoiceConversationEngine) {
    if let Ok(mut set) = MEMORY_CONSENT_GRANTS
        .get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()))
        .lock()
    {
        set.insert((origin.to_owned(), engine));
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn local_engine_store_path() -> Option<std::path::PathBuf> {
    Some(super::device::user_data_base()?.join("voice-conversation-engines.json"))
}

#[cfg(not(target_arch = "wasm32"))]
static LOCAL_ENGINE_CACHE: std::sync::OnceLock<
    std::sync::Mutex<Option<std::collections::HashMap<String, VoiceConversationEngine>>>,
> = std::sync::OnceLock::new();

#[cfg(not(target_arch = "wasm32"))]
static LOCAL_ENGINE_LOADING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[cfg(not(target_arch = "wasm32"))]
fn read_all_local_engines_from_file(
    path: &std::path::Path,
) -> std::collections::HashMap<String, VoiceConversationEngine> {
    let Ok(bytes) = std::fs::read(path) else {
        return std::collections::HashMap::new();
    };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return std::collections::HashMap::new();
    };
    let Some(obj) = value.as_object() else {
        return std::collections::HashMap::new();
    };
    obj.iter()
        .filter_map(|(k, v)| {
            let engine = VoiceConversationEngine::parse(v.as_str())?;
            Some((k.clone(), engine))
        })
        .collect()
}

#[cfg(all(test, not(target_arch = "wasm32")))]
fn read_local_engine_from_file(path: &std::path::Path, origin: &str) -> VoiceConversationEngine {
    read_all_local_engines_from_file(path)
        .get(origin)
        .copied()
        .unwrap_or(VoiceConversationEngine::Classic)
}

#[cfg(not(target_arch = "wasm32"))]
fn write_local_engine_to_file(
    path: &std::path::Path,
    origin: &str,
    engine: VoiceConversationEngine,
) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    if std::fs::create_dir_all(parent).is_err() {
        return false;
    }
    let mut map = std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    map.insert(
        origin.to_owned(),
        serde_json::Value::String(engine.as_str().to_owned()),
    );
    let Ok(payload) = serde_json::to_vec(&serde_json::Value::Object(map)) else {
        return false;
    };
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let tmp = parent.join(format!(
        "voice-conversation-engines.{}.{stamp:x}.tmp",
        std::process::id()
    ));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let written = (|| -> std::io::Result<()> {
        use std::io::Write;
        let mut file = opts.open(&tmp)?;
        file.write_all(&payload)?;
        file.flush()?;
        drop(file);
        std::fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
        return false;
    }
    true
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn read_local_conversation_engine(origin: &str) -> VoiceConversationEngine {
    let cache = LOCAL_ENGINE_CACHE.get_or_init(|| std::sync::Mutex::new(None));
    if let Ok(guard) = cache.lock()
        && let Some(map) = guard.as_ref()
    {
        return map
            .get(origin)
            .copied()
            .unwrap_or(VoiceConversationEngine::Classic);
    }
    // Warm the cache off the UI thread so rendering/polling never blocks on disk I/O.
    if !LOCAL_ENGINE_LOADING.swap(true, std::sync::atomic::Ordering::AcqRel) {
        let _ = std::thread::Builder::new()
            .name("rune-conv-engine-read".into())
            .spawn(move || {
                let loaded = local_engine_store_path()
                    .map(|path| read_all_local_engines_from_file(&path))
                    .unwrap_or_default();
                if let Ok(mut guard) = LOCAL_ENGINE_CACHE
                    .get_or_init(|| std::sync::Mutex::new(None))
                    .lock()
                {
                    match guard.as_mut() {
                        Some(existing) => {
                            for (k, v) in loaded {
                                existing.entry(k).or_insert(v);
                            }
                        }
                        None => *guard = Some(loaded),
                    }
                }
                ENGINE_CHANGE_EPOCH.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                LOCAL_ENGINE_LOADING.store(false, std::sync::atomic::Ordering::Release);
            });
    }
    VoiceConversationEngine::Classic
}

#[cfg(not(target_arch = "wasm32"))]
fn write_local_conversation_engine(origin: &str, engine: VoiceConversationEngine) -> bool {
    let Some(path) = local_engine_store_path() else {
        return false;
    };
    if let Ok(mut guard) = LOCAL_ENGINE_CACHE
        .get_or_init(|| std::sync::Mutex::new(None))
        .lock()
    {
        guard
            .get_or_insert_with(std::collections::HashMap::new)
            .insert(origin.to_owned(), engine);
    }
    let origin_owned = origin.to_owned();
    let _ = std::thread::Builder::new()
        .name("rune-conv-engine-write".into())
        .spawn(move || {
            let _ = write_local_engine_to_file(&path, &origin_owned, engine);
        });
    true
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn remote_conversation_engine_persists_independently_per_server_origin() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("codenomad-voice-conv-{stamp:x}"));
        let path = dir.join("voice-conversation-engines.json");

        assert_eq!(
            read_local_engine_from_file(&path, "https://remote-a.example"),
            VoiceConversationEngine::Classic
        );
        assert!(write_local_engine_to_file(
            &path,
            "https://remote-a.example",
            VoiceConversationEngine::GeminiLive
        ));
        assert!(write_local_engine_to_file(
            &path,
            "https://remote-b.example",
            VoiceConversationEngine::OpenAiRealtime
        ));
        assert_eq!(
            read_local_engine_from_file(&path, "https://remote-a.example"),
            VoiceConversationEngine::GeminiLive
        );
        assert_eq!(
            read_local_engine_from_file(&path, "https://remote-b.example"),
            VoiceConversationEngine::OpenAiRealtime
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clear_secrets_wipes_provider_keys_and_clear_markers_while_keeping_model_and_voice() {
        let mut conv = VoiceConversation::default();
        conv.gemini.api_key = TextEdit::new("gemini-secret");
        conv.gemini.clear_key = true;
        conv.gemini.model = TextEdit::new("gemini-2.5-flash");
        conv.gemini.model_edited = true;
        conv.gemini.voice = TextEdit::new("Kore");
        conv.gemini.voice_edited = true;
        conv.openai.api_key = TextEdit::new("openai-secret");
        conv.openai.clear_key = true;
        conv.openai.model = TextEdit::new("gpt-realtime");
        conv.openai.model_edited = true;
        conv.openai.voice = TextEdit::new("verse");
        conv.openai.voice_edited = true;

        conv.clear_secrets();

        assert!(conv.gemini.api_key.text.is_empty());
        assert!(!conv.gemini.clear_key);
        assert_eq!(conv.gemini.model.text, "gemini-2.5-flash");
        assert_eq!(conv.gemini.voice.text, "Kore");
        assert!(conv.openai.api_key.text.is_empty());
        assert!(!conv.openai.clear_key);
        assert_eq!(conv.openai.model.text, "gpt-realtime");
        assert_eq!(conv.openai.voice.text, "verse");
    }
}
