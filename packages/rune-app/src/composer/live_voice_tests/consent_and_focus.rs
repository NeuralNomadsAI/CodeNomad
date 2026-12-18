use std::sync::Arc;

use codenomad_client::{
    bounded,
    live_voice::{LiveVoiceEngine, LiveVoiceEvent, LiveVoiceSocket},
    settings::speech::VoiceConversationEngine,
};
use rune::{Env, Runtime};

use crate::{
    Message,
    composer::{
        live_voice::{self, LivePhase},
        speech,
    },
    platform::speech::{capture::mock_capture, live_audio, playback::mock_playback},
};

use super::ready_state;

#[test]
fn consent_dialog_stays_scrollable_with_visible_actions_on_short_viewport_and_restores_focus() {
    let (mut s, _rx) = ready_state();
    let _mic = mock_capture(true, None);
    let _pb = mock_playback(true);
    let (_audio_guard, _mock_audio) = live_audio::test_mock::install_mock();
    let backend = s.composer.picker.backend().unwrap().clone();
    s.composer.voice.mode = speech::Mode::Conversation;
    s.composer
        .live_voice
        .fixture_engine_for_backend(&backend, VoiceConversationEngine::OpenAiRealtime);
    let filler = "long background transcript message ".repeat(30);
    for i in 0..4 {
        s.messages.push(
            Message {
                id: format!("bg_{i}"),
                role: "assistant".into(),
                completed: true,
                body: format!("Background {i}: {filler}"),
                usage: None,
                parts: Vec::new(),
            }
            .into(),
        );
    }
    s.revision += 1;

    let mut rt = Runtime::new(s, crate::view, (480.0, 260.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..4 {
        rt.frame(0.02);
    }
    let chat_row_y_before = rt.presented("bg_3").map(|p| p.0[1]);

    // Activate Conversation footer button via keyboard to open consent dialog.
    rt.update(|_, tx| tx.focus("composer-conversation", true));
    rt.frame(0.02);
    let enter: rune::KeyEvent = rune::Key::Enter.into();
    rt.key(enter.clone());
    rt.key_up(enter);
    rt.frame(0.02);
    rt.frame(0.02);

    assert_eq!(
        rt.state.composer.live_voice.phase(),
        LivePhase::Consent(LiveVoiceEngine::OpenAiRealtime)
    );
    let focused = rt
        .elements()
        .into_iter()
        .find(|el| el.focused)
        .and_then(|el| el.key);
    assert_eq!(
        focused.as_deref(),
        Some("live-voice-consent-cancel"),
        "keyboard-opening consent dialog must focus Cancel"
    );

    let cancel = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("live-voice-consent-cancel"))
        .expect("cancel button");
    let confirm = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("live-voice-consent-confirm"))
        .expect("confirm button");
    let body = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("live-voice-consent-body"))
        .expect("consent disclosure scroll region");
    assert!(
        cancel.visible[2] > 0.0
            && cancel.visible[3] > 0.0
            && cancel.visible[1] >= 0.0
            && cancel.visible[1] + cancel.visible[3] <= 260.5,
        "cancel button must remain visible with non-zero bounds on short viewport: {:?}",
        cancel.visible
    );
    assert!(
        confirm.visible[2] > 0.0
            && confirm.visible[3] > 0.0
            && confirm.visible[1] >= 0.0
            && confirm.visible[1] + confirm.visible[3] <= 260.5,
        "confirm button must remain visible with non-zero bounds on short viewport: {:?}",
        confirm.visible
    );
    assert!(
        body.visible[2] > 0.0 && body.visible[3] > 0.0,
        "consent disclosure scroll region must have non-zero visible bounds: {:?}",
        body.visible
    );

    // Disclosure body is keyboard-focusable and consumes PageDown/Down without scrolling chat behind.
    rt.update(|_, tx| tx.focus("live-voice-consent-body", true));
    rt.frame(0.02);
    assert_eq!(
        rt.elements()
            .into_iter()
            .find(|el| el.focused)
            .and_then(|el| el.key)
            .as_deref(),
        Some("live-voice-consent-body"),
        "consent disclosure region must accept keyboard focus"
    );
    let page_down: rune::KeyEvent = rune::Key::PageDown.into();
    rt.key(page_down.clone());
    rt.key_up(page_down);
    for _ in 0..4 {
        rt.frame(0.02);
    }
    // `scrolled` is the offset ancestor viewports apply, so read it on the disclosure's content.
    let elements = rt.elements();
    let body_index = elements
        .iter()
        .position(|el| el.key.as_deref() == Some("live-voice-consent-body"))
        .expect("consent disclosure scroll region");
    let content = elements
        .iter()
        .find(|el| el.parent == Some(body_index))
        .expect("consent disclosure content");
    assert!(
        content.scrolled[1] > 0.0,
        "PageDown must scroll the consent disclosure itself: {:?}",
        content.scrolled
    );
    let chat_row_y_after = rt.presented("bg_3").map(|p| p.0[1]);
    assert_eq!(
        chat_row_y_after, chat_row_y_before,
        "scrolling consent disclosure must not scroll background chat"
    );

    // Escape from the focused disclosure body dismisses consent and restores focus to trigger.
    let esc: rune::KeyEvent = rune::Key::Escape.into();
    rt.key(esc.clone());
    rt.key_up(esc);
    rt.frame(0.02);
    rt.frame(0.02);
    assert_eq!(rt.state.composer.live_voice.phase(), LivePhase::Closed);
    let restored = rt
        .elements()
        .into_iter()
        .find(|el| el.focused)
        .and_then(|el| el.key);
    assert_eq!(
        restored.as_deref(),
        Some("composer-conversation"),
        "dismissing consent must restore focus to conversation trigger"
    );
}

#[test]
fn escape_dismisses_history_search_without_dismissing_active_live_voice_dock() {
    let (mut s, _cmd_rx) = ready_state();
    let _mic = mock_capture(true, None);
    let _pb = mock_playback(true);
    let (_audio_guard, _mock_audio) = live_audio::test_mock::install_mock();
    let backend = s.composer.picker.backend().unwrap().clone();
    crate::timeline::observe(&mut s, &crate::transport::Event::Connected(backend));
    s.composer
        .live_voice
        .fixture_engine(VoiceConversationEngine::OpenAiRealtime);

    let (_ev_tx, ev_rx) = bounded::<LiveVoiceEvent>(16);
    let (out_tx, _out_rx) = bounded::<String>(16);
    let sock = LiveVoiceSocket::from_test_channels(ev_rx, out_tx);
    let handle = live_audio::start_live_audio(24_000, 24_000, true, Arc::new(|| {}))
        .expect("mock live audio");
    live_voice::start_live_with_test_socket(&mut s, LiveVoiceEngine::OpenAiRealtime, sock, handle);

    let mut rt = Runtime::new(s, crate::view, (1100.0, 760.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.on_key = Some(crate::shell::keys);
    rt.frame(0.02);
    rt.frame(0.02);

    assert!(rt.state.composer.live_voice.is_open());
    assert!(rt.find("live-voice-conversation").is_some());

    // Open History Search while Live Voice dock is active.
    rt.update(|s, tx| crate::timeline::search::toggle(s, tx));
    rt.frame(0.02);
    rt.frame(0.02);
    assert!(
        crate::timeline::search::is_open(&rt.state),
        "history search must be open"
    );

    // Pressing Escape must dismiss History Search without terminating the active Live Voice dock.
    let esc: rune::KeyEvent = rune::Key::Escape.into();
    rt.key(esc.clone());
    rt.key_up(esc.clone());
    rt.frame(0.02);
    rt.frame(0.02);
    assert!(
        !crate::timeline::search::is_open(&rt.state),
        "Escape must dismiss history search"
    );
    assert!(
        rt.state.composer.live_voice.is_open(),
        "Escape dismissing another non-modal surface must not dismiss active Live Voice dock"
    );
    assert!(
        rt.find("live-voice-conversation").is_some(),
        "Live Voice dock must remain mounted after dismissing history search"
    );

    // When focus moves inside the Live Voice dock, Escape still dismisses it.
    rt.update(|_, tx| tx.focus("live-voice-close", true));
    rt.frame(0.02);
    rt.key(esc.clone());
    rt.key_up(esc);
    rt.frame(0.02);
    rt.frame(0.02);
    assert!(
        !rt.state.composer.live_voice.is_open(),
        "Escape with focus inside Live Voice dock must still dismiss it"
    );
}
