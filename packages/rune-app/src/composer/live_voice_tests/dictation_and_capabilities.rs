use codenomad_client::settings::speech::{VoiceConversationEngine, parse_speech_capabilities};
use rune::{Env, Runtime};
use rune_theme_codenomad::composer::VoiceHoldEvent;
use serde_json::json;

use crate::{
    composer::{live_voice::LivePhase, speech},
    platform::speech::{
        DictationRoute, SystemDictation, capture::mock_capture, live_audio, mock_dictation_route,
        mock_system_dictation, playback::mock_playback,
    },
};

use super::ready_state;

#[test]
fn dictation_routing_respects_hex_ready_hex_not_ready_and_preference_unavailable() {
    let (s, _rx) = ready_state();
    let _mic = mock_capture(true, None);

    {
        let _route = mock_dictation_route(DictationRoute::HexReady);
        assert_eq!(speech::unavailable_reason(&s), None);
    }
    {
        let _route = mock_dictation_route(DictationRoute::HexNotReady);
        assert_eq!(
            speech::unavailable_reason(&s),
            Some("voice.command.setupDictation")
        );
    }
    {
        let _route = mock_dictation_route(DictationRoute::PreferenceUnavailable);
        assert_eq!(
            speech::unavailable_reason(&s),
            Some("voice.command.setupDictation")
        );
    }
}

#[test]
fn the_system_engine_is_used_when_chosen_or_when_nothing_else_is_usable() {
    let (mut s, _rx) = ready_state();
    let _mic = mock_capture(true, None);
    let _system = mock_system_dictation(SystemDictation::VoiceTyping);
    let backend = s.composer.picker.backend().cloned().unwrap();
    // Whether a click records for the transcription service, after `route` was chosen.
    let mut press = |route, configured: bool| {
        let _route = mock_dictation_route(route);
        let caps = json!({
            "available": true,
            "configured": configured,
            "provider": "openai",
            "supportsStt": true,
            "supportsTts": true,
            "sttConfigured": configured,
            "ttsConfigured": false,
            "supportsStreamingTts": false
        });
        s.composer.voice.reset();
        s.composer
            .voice
            .fixture_capabilities_for_backend(&backend, parse_speech_capabilities(&caps).unwrap());
        let reason = speech::unavailable_reason(&s);
        speech::hold_event_for_test(
            &mut s,
            VoiceHoldEvent::PointerDown,
            &Default::default(),
            false,
        );
        (reason, s.composer.voice.is_recording())
    };

    assert_eq!(press(DictationRoute::Unchosen, true), (None, true));
    assert_eq!(press(DictationRoute::Unchosen, false), (None, false));
    assert_eq!(press(DictationRoute::System, true), (None, false));
    assert_eq!(
        press(DictationRoute::Api, false),
        (Some("voice.command.setupDictation"), false)
    );
}

#[test]
fn unavailable_voice_modes_keep_setup_path_reachable_and_show_reason() {
    let (mut s, _rx) = ready_state();
    let _mic = mock_capture(true, None);
    let _pb = mock_playback(false);
    let backend = s.composer.picker.backend().cloned().unwrap();
    s.composer.voice.fixture_capabilities_for_backend(
        &backend,
        parse_speech_capabilities(&json!({
            "available": true,
            "configured": false,
            "provider": "openai",
            "supportsStt": true,
            "supportsTts": true,
            "sttConfigured": false,
            "ttsConfigured": false,
            "supportsStreamingTts": false,
            "voiceConversation": {
                "geminiLive": { "configured": false },
                "openaiRealtime": { "configured": false }
            },
            "desktopVoiceConversationEngine": true
        }))
        .unwrap(),
    );
    s.composer
        .live_voice
        .fixture_engine(VoiceConversationEngine::GeminiLive);

    let mut rt = Runtime::new(s, crate::view, (1100.0, 760.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(0.02);

    // Open More actions: mode checkboxes remain selectable, expose unavailability reasons,
    // and offer a reachable Voice settings entry.
    let (mx, my) = rt.find("composer-more:trigger").expect("more trigger");
    rt.pointer_down(mx, my);
    rt.pointer_up(mx, my);
    rt.frame(0.02);
    rt.frame(0.02);
    assert!(
        rt.find("composer-more:item:voice").is_some(),
        "dictation mode item must stay selectable"
    );
    assert!(
        rt.find("composer-more:item:conversation").is_some(),
        "conversation mode item must stay selectable"
    );
    assert!(
        rt.find("composer-more:item:voice-settings").is_some(),
        "Voice settings shortcut must appear in More menu when setup can resolve unavailability"
    );

    // Selecting Dictation still toggles the mode independently and reveals a focusable
    // footer button that leads to Voice settings instead of a dead disabled control.
    let (dx, dy) = rt.find("composer-more:item:voice").expect("dictation item");
    rt.pointer_down(dx, dy);
    rt.pointer_up(dx, dy);
    rt.frame(0.02);
    rt.frame(0.02);
    assert_eq!(rt.state.composer.voice.mode, speech::Mode::Dictation);
    let voice_el = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("composer-voice"))
        .expect("composer-voice button");
    assert!(
        voice_el.focusable,
        "setup-resolvable unavailable dictation button must stay focusable/actionable"
    );
}

#[test]
fn capabilities_epoch_refreshes_same_session_and_missing_hardware_keeps_button_inert() {
    // 1. Missing hardware keeps the footer conversation button disabled, non-focusable, and inert.
    let (mut s, _rx) = ready_state();
    let _mic = mock_capture(false, None);
    let _pb = mock_playback(false);
    let (_audio_guard, _mock_audio) = live_audio::test_mock::install_mock();
    let backend = s.composer.picker.backend().unwrap().clone();
    s.composer.voice.mode = speech::Mode::Conversation;
    s.composer
        .live_voice
        .fixture_engine_for_backend(&backend, VoiceConversationEngine::OpenAiRealtime);
    let mut rt = Runtime::new(s, crate::view, (1100.0, 760.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(0.02);
    let btn = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("composer-conversation"))
        .expect("conversation footer button");
    assert!(
        btn.focusable,
        "missing hardware must keep conversation footer button keyboard-focusable so its explanation stays reachable"
    );
    let a11y = rt.accessibility_json();
    let btn_a11y = crate::test_ui::find_node(&a11y, "composer-conversation")
        .expect("conversation footer button should appear in accessibility tree");
    assert!(
        btn_a11y
            .get("states")
            .and_then(rune::rune_json::Value::as_array)
            .is_some_and(|states| states.iter().any(|s| s.as_str() == Some("disabled"))),
        "missing hardware must mark conversation footer button aria-disabled: {btn_a11y}"
    );
    let (bx, by) = rt.find("composer-conversation").expect("button center");
    rt.pointer_down(bx, by);
    rt.pointer_up(bx, by);
    rt.frame(0.02);
    assert_eq!(
        rt.state.composer.live_voice.phase(),
        LivePhase::Closed,
        "clicking disabled missing-hardware conversation button must stay inert"
    );

    // 2. Bumping voice capabilities change epoch (as Settings → Voice does on save/retry)
    // invalidates the composer's cached capabilities in the same session so it reloads from backend.
    // The mock guards hold serialising locks: release in reverse acquisition order
    // (live_audio -> playback -> capture) before re-acquiring to prevent AB-BA deadlock.
    drop(_audio_guard);
    drop(_pb);
    drop(_mic);
    let _mic_ok = mock_capture(true, None);
    let _pb_ok = mock_playback(true);
    let (_audio_guard_ok, _mock_audio_ok) = live_audio::test_mock::install_mock();
    let unconfigured = parse_speech_capabilities(&json!({
        "available": false,
        "configured": false,
        "provider": "openai",
        "supportsStt": false,
        "supportsTts": false,
        "sttConfigured": false,
        "ttsConfigured": false,
        "supportsStreamingTts": false,
        "ttsFormats": [],
        "streamingTtsFormats": [],
        "voiceConversation": {
            "geminiLive": { "configured": false },
            "openaiRealtime": { "configured": false }
        },
        "desktopVoiceConversationEngine": true
    }))
    .expect("parsed speech capabilities");
    rt.update(|s, _| {
        let backend = s.composer.picker.backend().unwrap().clone();
        s.composer
            .voice
            .fixture_capabilities_for_backend(&backend, unconfigured);
    });
    rt.frame(0.02);
    assert!(
        speech::loaded_capabilities(&rt.state).is_some_and(|c| !c.available),
        "initial session capabilities should reflect unconfigured provider"
    );
    crate::settings::bump_voice_capabilities_change_epoch(&rt.state);
    rt.frame(0.02);
    assert!(
        rt.state.composer.voice.capabilities_read_pending(),
        "bumping voice capabilities epoch must re-read composer capabilities in the same session"
    );
    assert!(
        speech::loaded_capabilities(&rt.state).is_some(),
        "the current capabilities stay usable until the re-read answers, so queued speech is not lost"
    );
    // The fixture server is unreachable, so the re-read fails: the last valid capabilities stay.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while rt.state.composer.voice.capabilities_read_pending() {
        assert!(
            std::time::Instant::now() < deadline,
            "the capabilities re-read never settled"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
        rt.frame(0.02);
    }
    assert!(
        speech::loaded_capabilities(&rt.state).is_some(),
        "a failed re-read must keep the last valid capabilities so Classic replies are still spoken"
    );
}
