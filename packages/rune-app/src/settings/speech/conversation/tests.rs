use super::{
    EngineReply, VoiceConversation,
    storage::{read_local_engine_from_file, write_local_engine_to_file},
};
use crate::settings::preferences::Preferences;
use codenomad_client::{bounded, settings::speech::VoiceConversationEngine};
use rune::Waker;

#[cfg(not(mobile))]
#[test]
fn reading_and_conversation_follow_the_voice_in_use() {
    use crate::{platform, settings::speech::CapState, settings::speech::Speech, strings::t};
    let _voice = platform::speech::system_voice::mock_system_voice(true);
    let _playback = platform::speech::playback::mock_playback(true);
    // No key at all, then a configured provider this device has chosen against.
    for chosen in [false, true] {
        platform::speech::system_voice::choose(chosen);
        let mut prefs = Preferences::default();
        prefs.fixture_server(serde_json::json!({}));
        let mut speech = Speech {
            cap_state: CapState::Loaded,
            ..Default::default()
        };
        speech.cached_caps =
            codenomad_client::settings::speech::parse_speech_capabilities(&serde_json::json!({
                "available": true, "configured": chosen, "supportsTts": true,
                "ttsConfigured": chosen, "ttsFormats": ["mp3", "wav"], "ttsProvider": "openai",
                "soundProviders": [{"id": "openai", "name": "OpenAI",
                    "key": if chosen { "saved" } else { "missing" }, "ttsModel": "tts-1"}]
            }));
        speech.conversation.engine_loaded = true;
        assert!(speech.reads_with_system(), "chosen={chosen}");
        let mut rt = rune::Runtime::new(
            (speech, std::rc::Rc::new(std::cell::RefCell::new(prefs))),
            |s, cx| {
                rune_theme_codenomad::settings::render(cx, false, None, |_| {
                    crate::strings::with_locale("en", || {
                        type Harness = (Speech, std::rc::Rc<std::cell::RefCell<Preferences>>);
                        let speech: fn(&mut Harness) -> &mut Speech = |s| &mut s.0;
                        s.0.view(
                            Some(&s.1),
                            None,
                            &s.1,
                            true,
                            &mut Vec::new(),
                            speech,
                            |_, _| {},
                        )
                    })
                })
            },
            (760.0, 900.0),
            rune::Env::new(false, 1.0),
        );
        rt.frame(0.02);
        let tree = rt.accessibility_json().to_string();
        let setup = crate::strings::with_locale("en", || t("voice.command.setupPlayback"));
        assert!(!tree.contains(setup), "chosen={chosen}");
        let unready = crate::strings::with_locale("en", || t("settings.voice.notConfigured"));
        assert!(
            !tree.contains(&format!("OpenAI ({unready})")),
            "chosen={chosen}"
        );
    }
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
