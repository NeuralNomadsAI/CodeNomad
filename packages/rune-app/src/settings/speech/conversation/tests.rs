use super::{
    EngineReply, VoiceConversation,
    storage::{read_local_engine_from_file, write_local_engine_to_file},
};
use crate::settings::preferences::Preferences;
use codenomad_client::{bounded, settings::speech::VoiceConversationEngine};
use rune::Waker;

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
