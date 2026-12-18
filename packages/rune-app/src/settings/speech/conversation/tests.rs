use super::super::Speech;
use super::{
    EngineReply, VoiceConversation,
    storage::{read_local_engine_from_file, write_local_engine_to_file},
};
use crate::{
    files::test_http::{Http, wait},
    platform,
    settings::preferences::Preferences,
};
use codenomad_client::{
    bounded,
    settings::speech::{
        VoiceConversationConfig, VoiceConversationDraft, VoiceConversationEngine,
        VoiceConversationProvider,
    },
};
use rune::{TextEdit, Waker};
use serde_json::json;

async fn uncertain_provider_save(wake: &Waker) -> (Http, Preferences, Speech) {
    let http = Http::new().await;
    let mut prefs = Preferences::default();
    prefs.backend = Some(http.backend.clone());
    prefs.fixture();
    prefs.fixture_server(json!({}));
    let mut speech = Speech::default();
    speech.poll(&mut prefs, wake, false);
    speech.conversation.engine = VoiceConversationEngine::GeminiLive;
    speech.conversation.gemini.model = TextEdit::new("submitted");
    speech.conversation.gemini.model_edited = true;
    speech.conversation.save(&mut prefs, Some(wake));
    let patch = http.accept().await;
    assert_eq!(
        patch.body,
        json!({"voiceConversation":{"geminiLive":{"model":"submitted"}}})
    );
    drop(patch);
    wait(async {
        while prefs.speech.saving() {
            speech.poll(&mut prefs, wake, false);
            tokio::task::yield_now().await;
        }
    })
    .await;
    assert!(prefs.speech.needs_reconciliation());
    (http, prefs, speech)
}

async fn settle_server(prefs: &mut Preferences, speech: &mut Speech, wake: &Waker) {
    wait(async {
        loop {
            prefs.poll();
            speech.poll(prefs, wake, false);
            if prefs.speech_server_ready() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await;
}

#[test]
fn audit_prefs_voice_retry_during_readback_keeps_provider_draft_after_playback_save() {
    platform::block_on(async {
        let wake: Waker = std::sync::Arc::new(|| {});
        let (http, mut prefs, mut speech) = uncertain_provider_save(&wake).await;
        speech.request_retry(&mut prefs);
        prefs.poll();
        let get = http.accept().await;
        assert!(
            get.header
                .starts_with("GET /api/storage/config/server?authoritative=1 ")
        );
        get.reply(200, json!({})).await;
        settle_server(&mut prefs, &mut speech, &wake).await;

        speech.drafts.playback_mode =
            Some(codenomad_client::settings::speech::SpeechPlaybackMode::Buffered);
        speech.save(&mut prefs);
        let patch = http.accept().await;
        let playback = json!({"speech":{"playbackMode":"buffered"}});
        assert_eq!(patch.body, playback);
        patch.reply(200, playback).await;
        settle_server(&mut prefs, &mut speech, &wake).await;
        assert_eq!(speech.conversation.gemini.model.text, "submitted");
    });
}

#[test]
fn audit_prefs_voice_late_readback_keeps_new_edits_for_the_same_provider() {
    platform::block_on(async {
        let wake: Waker = std::sync::Arc::new(|| {});
        let (http, mut prefs, mut speech) = uncertain_provider_save(&wake).await;
        prefs.poll();
        let get = http.accept().await;
        assert!(
            get.header
                .starts_with("GET /api/storage/config/server?authoritative=1 ")
        );
        let draft = &mut speech.conversation.gemini;
        draft.model = TextEdit::new("newer");
        draft.voice = TextEdit::new("Kore");
        draft.voice_edited = true;
        draft.api_key = TextEdit::new("fixture");
        get.reply(
            200,
            json!({"voiceConversation":{"geminiLive":{"model":"submitted"}}}),
        )
        .await;
        settle_server(&mut prefs, &mut speech, &wake).await;
        assert!(!prefs.speech.has_unconfirmed());
        let draft = speech.conversation.gemini.to_draft();
        assert_eq!(draft.model.as_deref(), Some("newer"));
        assert_eq!(draft.voice.as_deref(), Some("Kore"));
        assert_eq!(draft.api_key, Some(Some("fixture".into())));
    });
}

#[test]
fn audit_prefs_voice_local_engine_follows_completed_background_read() {
    let origin = "https://voice-cache.test";
    let mut conv = VoiceConversation {
        scope_origin: Some(origin.into()),
        ..Default::default()
    };
    let mut cache = std::collections::HashMap::new();
    conv.poll_local_engine(0, |key| cache.get(key).copied().unwrap_or_default());
    assert_eq!(conv.engine, VoiceConversationEngine::Classic);
    cache.insert(origin, VoiceConversationEngine::GeminiLive);
    conv.poll_local_engine(1, |key| cache.get(key).copied().unwrap_or_default());
    assert_eq!(conv.engine, VoiceConversationEngine::GeminiLive);
}

#[test]
fn audit_prefs_voice_saving_openai_keeps_unsaved_gemini_changes() {
    let mut conv = VoiceConversation::default();
    conv.gemini.model = TextEdit::new("gemini-draft");
    conv.gemini.api_key = TextEdit::new("fixture");
    conv.engine = VoiceConversationEngine::OpenAiRealtime;
    conv.openai.model = TextEdit::new("gpt-realtime");
    conv.pending_save = Some((
        VoiceConversationProvider::OpenAiRealtime,
        conv.openai.to_draft(),
    ));
    let mut saved = VoiceConversationConfig::default();
    saved.openai_realtime.model = Some("gpt-realtime".into());
    conv.sync_config(&saved, true);

    assert_eq!(conv.openai.to_draft(), VoiceConversationDraft::default());
    assert_eq!(conv.gemini.model.text, "gemini-draft");
    assert_eq!(conv.gemini.api_key.text, "fixture");
}

#[test]
fn audit_prefs_voice_retry_during_engine_save_allows_another_selection() {
    let (tx, rx) = bounded(1);
    let mut conv = VoiceConversation {
        changing_engine: true,
        flight: Some(rx),
        ..Default::default()
    };
    conv.retry();
    let saved = VoiceConversationEngine::GeminiLive;
    tx.try_send(EngineReply::Saved(Some(saved))).unwrap();
    let wake: Waker = std::sync::Arc::new(|| {});
    conv.poll(&Preferences::default(), None, &wake, false);
    assert_eq!(conv.engine, saved);
    assert!(
        !conv.changing_engine,
        "the selector remains locked after the reply"
    );
}

#[cfg(not(mobile))]
#[test]
fn audit_prefs_voice_failed_engine_store_read_preserves_other_origins() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("voice-conversation-engines.json");
    let truncated = r#"{"https://a.test":"gemini-live","#;
    std::fs::write(&path, truncated).unwrap();
    let saved = write_local_engine_to_file(
        &path,
        "https://b.test",
        VoiceConversationEngine::OpenAiRealtime,
    );
    assert_eq!(std::fs::read_to_string(path).unwrap(), truncated);
    assert!(!saved);
}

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
