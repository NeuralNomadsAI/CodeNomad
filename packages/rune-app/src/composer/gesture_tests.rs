//! Deterministic gesture-validity regression tests for composer dictation and live voice.
use std::{cell::RefCell, rc::Rc, sync::Arc};

use codenomad_client::{
    bounded,
    live_voice::{LiveVoiceCloseReason, LiveVoiceEngine, LiveVoiceEvent, LiveVoiceSocket},
    settings::speech::{VoiceConversationEngine, parse_speech_capabilities},
};
use rune::{Tx, edit::TextEdit};
use rune_theme_codenomad::composer::VoiceHoldEvent;
use serde_json::json;

use super::{
    live_voice::{self, LivePhase, LiveStopReason},
    recall, speech, view,
};
use crate::{
    Phase, State,
    platform::speech::{
        DictationRoute, capture::mock_capture, live_audio, mock_dictation_route,
        playback::mock_playback,
    },
    screen::Editor,
};

fn bound_voice_state() -> (State, crate::backend::Backend) {
    let mut s = crate::init();
    s.show_chat();
    s.phase = Phase::Ready;
    s.chat_title = "Session A".into();
    let (cmd_tx, _cmd_rx) = bounded(16);
    s.commands = Some(cmd_tx);
    crate::settings::fixture_settings(&mut s, json!({ "showPromptVoiceInput": true }));
    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.workspace = "ws_1".into();
    backend.session = "ses_1".into();
    s.composer.picker.bind(backend.clone());
    s.composer.voice.fixture_capabilities_for_backend(
        &backend,
        parse_speech_capabilities(&json!({
            "available": true,
            "configured": true,
            "provider": "openai",
            "supportsStt": true,
            "supportsTts": true,
            "sttConfigured": true,
            "ttsConfigured": true,
            "supportsStreamingTts": true,
            "ttsFormats": ["mp3", "wav"],
            "streamingTtsFormats": ["mp3", "wav"],
            "voiceConversation": {
                "geminiLive": { "configured": true },
                "openaiRealtime": { "configured": true }
            },
            "desktopVoiceConversationEngine": true
        }))
        .unwrap(),
    );
    (s, backend)
}

#[test]
fn dictation_rejects_auto_insert_after_text_selection_and_recall_aba_returns() {
    let (mut s, _backend) = bound_voice_state();
    s.composer.voice.mode = speech::Mode::Dictation;
    let mut tx = Tx::default();

    // 1. Text A -> B -> A returning to identical text & caret routes to recovery instead of auto-inserting.
    s.draft = TextEdit::new("hello");
    s.draft.set_caret(5);
    let (tx1, rx1) = bounded::<Result<String, &'static str>>(1);
    let _c1 = speech::fixture_transcribing(&mut s, rx1);
    s.draft.insert("x");
    view::changed(&mut s, &mut tx);
    s.draft.set_selection(5, 6);
    s.draft.insert("");
    view::changed(&mut s, &mut tx);
    assert_eq!(s.draft.text, "hello");
    assert_eq!(s.draft.range(), (5, 5));
    tx1.try_send(Ok("spoken after edit".into())).unwrap();
    assert!(speech::poll(&mut s, &mut tx));
    assert_eq!(s.draft.text, "hello");
    assert_eq!(speech::recovered_transcript(&s), Some("spoken after edit"));
    speech::discard_recovered_transcript_for(&mut s, &mut tx, None);

    // 2. Selection A -> B -> A observed through Editor::Composer / poll routes to recovery.
    let scope = s.input_scope.clone();
    let (tx2, rx2) = bounded::<Result<String, &'static str>>(1);
    let _c2 = speech::fixture_transcribing(&mut s, rx2);
    s.editor(&scope, Editor::Composer).set_caret(0);
    s.editor(&scope, Editor::Composer).set_caret(5);
    assert_eq!(s.draft.range(), (5, 5));
    tx2.try_send(Ok("spoken after selection".into())).unwrap();
    assert!(speech::poll(&mut s, &mut tx));
    assert_eq!(s.draft.text, "hello");
    assert_eq!(
        speech::recovered_transcript(&s),
        Some("spoken after selection")
    );
    speech::discard_recovered_transcript_for(&mut s, &mut tx, None);

    // 3. Recall A -> B -> A returning to identical fresh draft also routes to recovery.
    s.prompt_history.fixture_push("", "", "older".into());
    let (tx3, rx3) = bounded::<Result<String, &'static str>>(1);
    let _c3 = speech::fixture_transcribing(&mut s, rx3);
    assert!(recall::step(&mut s, true, true, &mut tx));
    assert!(recall::step(&mut s, false, true, &mut tx));
    assert_eq!(s.draft.text, "hello");
    assert_eq!(s.draft.range(), (5, 5));
    tx3.try_send(Ok("spoken after recall".into())).unwrap();
    assert!(speech::poll(&mut s, &mut tx));
    assert_eq!(s.draft.text, "hello");
    assert_eq!(
        speech::recovered_transcript(&s),
        Some("spoken after recall")
    );
}

#[test]
fn dictation_rejects_conversation_aba_and_isolates_old_requester_from_new_dictation() {
    let _mic = mock_capture(true, None);
    let _route = mock_dictation_route(DictationRoute::Api);
    let _pb = mock_playback(true);
    let (mut s, b1) = bound_voice_state();
    s.composer.voice.mode = speech::Mode::Dictation;
    let mut tx = Tx::default();

    // 1. Conversation binding A -> B -> A (even without renew_scope) cancels stale transcription.
    let mut b2 = b1.clone();
    b2.session = "ses_2".into();
    let (tx_stale, rx_stale) = bounded::<Result<String, &'static str>>(1);
    let cancelled = speech::fixture_transcribing(&mut s, rx_stale);
    s.composer.picker.bind(b2);
    s.composer.picker.bind(b1);
    let _ = tx_stale.try_send(Ok("must not land".into()));
    assert!(speech::poll(&mut s, &mut tx));
    assert!(cancelled.is_closed());
    assert!(s.draft.text.is_empty());
    assert_eq!(speech::recovered_transcript(&s), None);

    // 2. Old hold/cancel occurrence cannot stop or release the next recording/transcription.
    let bound_first = RefCell::new(None);
    assert!(speech::hold_event_for_test(
        &mut s,
        VoiceHoldEvent::PointerDown,
        &bound_first,
        false,
    ));
    let occ1 = s.composer.voice.dictation_occurrence().unwrap();
    assert!(s.composer.voice.is_recording());
    // Cancel recording #1, then start recording #2 in the same input_scope.
    assert!(s.composer.voice.cancel_dictation_for(&occ1));
    assert!(!s.composer.voice.is_recording());

    let bound_second = RefCell::new(None);
    assert!(speech::hold_event_for_test(
        &mut s,
        VoiceHoldEvent::PointerDown,
        &bound_second,
        false,
    ));
    let occ2 = s.composer.voice.dictation_occurrence().unwrap();
    assert!(!Rc::ptr_eq(&occ1, &occ2));

    // Stale PointerUp, Escape, and cancel_dictation_for from occurrence #1 must not disturb #2.
    assert!(!speech::hold_event_for_test(
        &mut s,
        VoiceHoldEvent::PointerUp { cancelled: true },
        &bound_first,
        true,
    ));
    assert!(!speech::hold_event_for_test(
        &mut s,
        VoiceHoldEvent::Escape,
        &bound_first,
        true,
    ));
    assert!(!s.composer.voice.cancel_dictation_for(&occ1));
    assert!(s.composer.voice.is_recording());
    assert!(s.composer.voice.cancel_dictation_for(&occ2));
    assert!(!s.composer.voice.is_recording());

    // 3. Stale recovery banner occurrence cannot insert or discard a newer recovered transcript.
    s.draft = TextEdit::new("base");
    s.draft.set_caret(4);
    let (tx_r1, rx_r1) = bounded::<Result<String, &'static str>>(1);
    let _ = speech::fixture_transcribing(&mut s, rx_r1);
    s.draft.insert("1");
    view::changed(&mut s, &mut tx);
    tx_r1.try_send(Ok("first recovery".into())).unwrap();
    assert!(speech::poll(&mut s, &mut tx));
    let rec1 = speech::recovered_occurrence(&s).unwrap();
    speech::discard_recovered_transcript_for(&mut s, &mut tx, Some(&rec1));
    assert_eq!(speech::recovered_transcript(&s), None);

    let (tx_r2, rx_r2) = bounded::<Result<String, &'static str>>(1);
    let _ = speech::fixture_transcribing(&mut s, rx_r2);
    s.draft.insert("2");
    view::changed(&mut s, &mut tx);
    tx_r2.try_send(Ok("second recovery".into())).unwrap();
    assert!(speech::poll(&mut s, &mut tx));
    let rec2 = speech::recovered_occurrence(&s).unwrap();
    assert!(!Rc::ptr_eq(&rec1, &rec2));

    // Stale occurrence #1 cannot discard or insert recovery #2.
    speech::discard_recovered_transcript_for(&mut s, &mut tx, Some(&rec1));
    speech::insert_recovered_transcript_for(&mut s, &mut tx, Some(&rec1));
    assert_eq!(speech::recovered_transcript(&s), Some("second recovery"));
    assert_eq!(s.draft.text, "base12");

    // Current occurrence #2 inserts cleanly.
    speech::insert_recovered_transcript_for(&mut s, &mut tx, Some(&rec2));
    assert_eq!(speech::recovered_transcript(&s), None);
    assert_eq!(s.draft.text, "base12 second recovery");
}

#[test]
fn dictation_accepts_legitimate_identical_content_when_draft_is_untouched() {
    let (mut s, _backend) = bound_voice_state();
    s.composer.voice.mode = speech::Mode::Dictation;
    let mut tx = Tx::default();
    s.draft = TextEdit::new("same");
    s.draft.set_caret(4);

    // Accessing the composer editor without changing selection/text must not invalidate dictation.
    let scope = s.input_scope.clone();
    let (tx1, rx1) = bounded::<Result<String, &'static str>>(1);
    let _c1 = speech::fixture_transcribing(&mut s, rx1);
    let _ = s.editor(&scope, Editor::Composer);
    tx1.try_send(Ok("same".into())).unwrap();
    assert!(speech::poll(&mut s, &mut tx));
    assert_eq!(s.draft.text, "same same");
    assert_eq!(speech::recovered_transcript(&s), None);

    // Repeating identical dictated text on the untouched updated draft also succeeds.
    let (tx2, rx2) = bounded::<Result<String, &'static str>>(1);
    let _c2 = speech::fixture_transcribing(&mut s, rx2);
    tx2.try_send(Ok("same".into())).unwrap();
    assert!(speech::poll(&mut s, &mut tx));
    assert_eq!(s.draft.text, "same same same");
    assert_eq!(speech::recovered_transcript(&s), None);
}

#[test]
fn live_voice_rejects_conversation_aba_dismisses_ended_and_isolates_occurrences() {
    let _mic = mock_capture(true, None);
    let _pb = mock_playback(true);
    let (mut s, b1) = bound_voice_state();
    let mut tx = Tx::default();
    s.composer.voice.mode = speech::Mode::Conversation;
    s.composer
        .live_voice
        .fixture_engine_for_backend(&b1, VoiceConversationEngine::OpenAiRealtime);

    // 1. Consent conversation A -> B -> A (without renew_scope) dismisses stale consent.
    live_voice::toggle_conversation(&mut s);
    assert_eq!(
        s.composer.live_voice.phase(),
        LivePhase::Consent(LiveVoiceEngine::OpenAiRealtime)
    );
    let consent_occ1 = s.composer.live_voice.occurrence().unwrap();
    let mut b2 = b1.clone();
    b2.session = "ses_2".into();
    s.composer.picker.bind(b2);
    s.composer.picker.bind(b1.clone());
    assert!(live_voice::poll(&mut s, &mut tx));
    assert_eq!(s.composer.live_voice.phase(), LivePhase::Closed);

    // 2. Stale consent occurrence cannot confirm or dismiss a newer consent dialog in same scope.
    live_voice::toggle_conversation(&mut s);
    let consent_occ2 = s.composer.live_voice.occurrence().unwrap();
    assert!(!Rc::ptr_eq(&consent_occ1, &consent_occ2));
    assert!(!live_voice::confirm_consent_for(
        &mut s,
        LiveVoiceEngine::OpenAiRealtime,
        &consent_occ1,
    ));
    assert!(!live_voice::dismiss_for(&mut s, &consent_occ1));
    assert_eq!(
        s.composer.live_voice.phase(),
        LivePhase::Consent(LiveVoiceEngine::OpenAiRealtime)
    );
    assert!(live_voice::dismiss_for(&mut s, &consent_occ2));
    assert_eq!(s.composer.live_voice.phase(), LivePhase::Closed);

    // 3. Stale live session occurrence cannot stop or dismiss the next live session, and
    // LivePhase::Ended is dismissed on scope/session change.
    let start_session = |s: &mut State| {
        let (_audio_guard, mock_audio) = live_audio::test_mock::install_mock();
        let handle = live_audio::start_live_audio(24_000, 24_000, true, Arc::new(|| {})).unwrap();
        let (events_tx, events_rx) = bounded(8);
        let (out_tx, _out_rx) = bounded(8);
        let socket = LiveVoiceSocket::from_test_channels(events_rx, out_tx);
        live_voice::start_live_with_test_socket(s, LiveVoiceEngine::OpenAiRealtime, socket, handle);
        (events_tx, mock_audio)
    };

    let (_events1, _audio1) = start_session(&mut s);
    let live_occ1 = s.composer.live_voice.occurrence().unwrap();
    assert!(live_voice::stop_live_for(&mut s, &live_occ1));
    assert!(live_voice::dismiss_for(&mut s, &live_occ1));

    // Legitimate restart with identical engine and session gets a fresh occurrence and runs.
    let (events2, _audio2) = start_session(&mut s);
    let live_occ2 = s.composer.live_voice.occurrence().unwrap();
    assert!(!Rc::ptr_eq(&live_occ1, &live_occ2));
    assert!(!live_voice::stop_live_for(&mut s, &live_occ1));
    assert!(!live_voice::dismiss_for(&mut s, &live_occ1));
    assert_eq!(
        s.composer.live_voice.phase(),
        LivePhase::Starting(LiveVoiceEngine::OpenAiRealtime)
    );

    // Provider error ends session #2; stale stop_live_for must not overwrite the error reason.
    events2
        .try_send(LiveVoiceEvent::Closed(LiveVoiceCloseReason::ProviderError))
        .unwrap();
    assert!(live_voice::poll(&mut s, &mut tx));
    assert_eq!(
        s.composer.live_voice.phase(),
        LivePhase::Ended(
            LiveVoiceEngine::OpenAiRealtime,
            LiveStopReason::ProviderError,
        )
    );
    assert!(!live_voice::stop_live_for(&mut s, &live_occ2));
    assert_eq!(
        s.composer.live_voice.phase(),
        LivePhase::Ended(
            LiveVoiceEngine::OpenAiRealtime,
            LiveStopReason::ProviderError,
        )
    );

    // Renewing scope / switching session must dismiss the Ended dock too.
    s.renew_scope();
    assert!(live_voice::poll(&mut s, &mut tx));
    assert_eq!(s.composer.live_voice.phase(), LivePhase::Closed);
}
