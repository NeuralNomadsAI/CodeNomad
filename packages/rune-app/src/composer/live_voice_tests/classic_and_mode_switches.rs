use codenomad_client::{
    bounded, live_voice::LiveVoiceEngine, settings::speech::VoiceConversationEngine,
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
fn classic_conversation_mode_auto_speaks_new_replies_and_exposes_pause_and_stop() {
    let (mut s, _rx) = ready_state();
    let _pb = mock_playback(true);
    s.composer
        .live_voice
        .fixture_engine(VoiceConversationEngine::Classic);
    // Pre-existing completed assistant message must NOT be auto-spoken on enable.
    s.messages.push(
        Message {
            id: "old_1".into(),
            role: "assistant".into(),
            completed: true,
            body: "Old message".into(),
            usage: None,
            parts: Vec::new(),
        }
        .into(),
    );

    let mut rt = Runtime::new(s, crate::view, (1100.0, 760.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(0.02);

    rt.update(|s, _| {
        assert!(crate::chat::speech::toggle_conversation_mode(s));
    });
    rt.frame(0.02);

    assert!(crate::chat::speech::is_conversation_mode(&rt.state));
    assert!(rt.find("classic-conversation-bar").is_some());
    assert!(rt.find("classic-conversation-pause").is_some());
    assert!(rt.find("classic-conversation-stop").is_some());
    assert!(
        !rt.state
            .transcript_display
            .messages
            .speech
            .has_active_or_queued(),
        "historical assistant messages must not be spoken when toggling conversation mode on"
    );

    // Pause keeps conversation mode active while holding queue dispatch.
    rt.update(|s, _| crate::chat::speech::toggle_conversation_pause(s));
    rt.frame(0.02);
    assert!(
        rt.state
            .transcript_display
            .messages
            .speech
            .conversation_paused
    );

    // Plain assistant reply without a leading ```spoken block MUST NOT be queued.
    rt.update(|s, _| {
        s.messages.push(
            Message {
                id: "plain_1".into(),
                role: "assistant".into(),
                completed: true,
                body: "Long technical reply without a spoken block.".into(),
                usage: None,
                parts: Vec::new(),
            }
            .into(),
        );
    });
    rt.frame(0.02);
    assert!(
        !rt.state
            .transcript_display
            .messages
            .speech
            .has_active_or_queued(),
        "assistant replies without a leading spoken block must not be auto-spoken"
    );

    // New completed assistant message with a leading ```spoken block queues cleanly.
    rt.update(|s, _| {
        s.messages.push(
            Message {
                id: "new_1".into(),
                role: "assistant".into(),
                completed: true,
                body: "```spoken\nReady for review.\n```\nFull details.".into(),
                usage: None,
                parts: Vec::new(),
            }
            .into(),
        );
    });
    rt.frame(0.02);
    assert!(
        rt.state
            .transcript_display
            .messages
            .speech
            .has_active_or_queued()
    );

    // Stop clears active & queued playback without disabling conversation mode.
    rt.update(|s, _| {
        crate::chat::speech::stop(s);
    });
    rt.frame(0.02);
    assert!(crate::chat::speech::is_conversation_mode(&rt.state));
    assert!(
        !rt.state
            .transcript_display
            .messages
            .speech
            .has_active_or_queued()
    );
}

#[test]
fn mode_switches_dismiss_consent_stop_classic_playback_and_ignore_late_transcription() {
    let (mut s, _rx) = ready_state();
    let _mic = mock_capture(true, None);
    let _pb = mock_playback(true);
    let (_audio_guard, _mock_audio) = live_audio::test_mock::install_mock();
    let orig = s.composer.picker.backend().unwrap().clone();
    s.composer.voice.mode = speech::Mode::Conversation;
    s.composer
        .live_voice
        .fixture_engine_for_backend(&orig, VoiceConversationEngine::OpenAiRealtime);
    live_voice::toggle_conversation(&mut s);
    assert_eq!(
        s.composer.live_voice.phase(),
        LivePhase::Consent(LiveVoiceEngine::OpenAiRealtime)
    );

    let mut rt = Runtime::new(s, crate::view, (1100.0, 760.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(0.02);

    // 1. Session change dismisses pending consent so stale confirmation cannot persist consent.
    let mut next = orig.clone();
    next.session = "ses_2".into();
    rt.update(move |s, _| {
        s.composer.picker.bind(next.clone());
    });
    rt.frame(0.02);
    assert_eq!(
        rt.state.composer.live_voice.phase(),
        LivePhase::Closed,
        "session switch must dismiss pending consent"
    );

    // 2. Switching from Conversation to Dictation dismisses consent dialog.
    rt.update(move |s, _| {
        s.composer.picker.bind(orig.clone());
        live_voice::toggle_conversation(s);
    });
    rt.frame(0.02);
    assert_eq!(
        rt.state.composer.live_voice.phase(),
        LivePhase::Consent(LiveVoiceEngine::OpenAiRealtime)
    );
    rt.update(|s, _| speech::select_mode(s, speech::Mode::Dictation));
    rt.frame(0.02);
    assert_eq!(rt.state.composer.voice.mode, speech::Mode::Dictation);
    assert_eq!(rt.state.composer.live_voice.phase(), LivePhase::Closed);

    // 3. Direct click on transcribing footer button cancels transcription while staying in Dictation.
    let (tx_reply, rx_reply) = bounded::<Result<String, &'static str>>(1);
    let mut cancelled = None;
    rt.update(|s, _| {
        cancelled = Some(speech::fixture_transcribing(s, rx_reply));
    });
    let cancelled = cancelled.expect("cancelled receiver");
    rt.frame(0.02);
    let (vx, vy) = rt.find("composer-voice").expect("transcribing button");
    rt.pointer_down(vx, vy);
    rt.pointer_up(vx, vy);
    rt.frame(0.02);
    assert!(
        cancelled.is_closed(),
        "clicking transcribing button must cancel transcription"
    );
    assert_eq!(rt.state.composer.voice.mode, speech::Mode::Dictation);
    let _ = tx_reply.try_send(Ok("must not appear".into()));
    rt.frame(0.02);
    assert!(rt.state.draft.text.is_empty());

    // 4. Switching away from Dictation while transcribing ignores late transcription replies.
    let (tx_late, rx_late) = bounded::<Result<String, &'static str>>(1);
    let mut cancelled_late = None;
    rt.update(|s, _| {
        cancelled_late = Some(speech::fixture_transcribing(s, rx_late));
    });
    let cancelled_late = cancelled_late.expect("cancelled_late receiver");
    rt.frame(0.02);
    let (mx, my) = rt.find("composer-more:trigger").expect("more trigger");
    rt.pointer_down(mx, my);
    rt.pointer_up(mx, my);
    rt.frame(0.02);
    let (cx, cy) = rt
        .find("composer-more:item:conversation")
        .expect("conversation item");
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(0.02);
    rt.frame(0.02);
    assert!(cancelled_late.is_closed());
    let _ = tx_late.try_send(Ok("late dictation text".into()));
    rt.frame(0.02);
    assert!(
        rt.state.draft.text.is_empty(),
        "late transcription must not insert into draft after switching modes"
    );

    // 5. Switching away from Conversation while Classic playback is active/queued stops playback and disables it.
    let (_tx_synth, rx_synth) = bounded(1);
    let mut synth_cancelled = None;
    rt.update(|s, _| {
        s.composer
            .live_voice
            .fixture_engine(VoiceConversationEngine::Classic);
        assert!(crate::chat::speech::toggle_conversation_mode(s));
        let scope = std::rc::Rc::downgrade(&s.input_scope);
        synth_cancelled = Some(s.transcript_display.messages.speech.fixture_synthesizing(
            "classic_active_1",
            scope,
            rx_synth,
        ));
        s.messages.push(
            Message {
                id: "classic_stop_1".into(),
                role: "assistant".into(),
                completed: true,
                body: "```spoken\nTesting mode switch stop.\n```".into(),
                usage: None,
                parts: Vec::new(),
            }
            .into(),
        );
    });
    let synth_cancelled = synth_cancelled.expect("synth_cancelled receiver");
    rt.frame(0.02);
    assert!(
        rt.state
            .transcript_display
            .messages
            .speech
            .has_active_or_queued()
    );
    let (mx, my) = rt.find("composer-more:trigger").expect("more trigger");
    rt.pointer_down(mx, my);
    rt.pointer_up(mx, my);
    rt.frame(0.02);
    let (dx, dy) = rt.find("composer-more:item:voice").expect("dictation item");
    rt.pointer_down(dx, dy);
    rt.pointer_up(dx, dy);
    rt.frame(0.02);
    rt.frame(0.02);
    assert!(!crate::chat::speech::is_conversation_mode(&rt.state));
    assert!(
        synth_cancelled.is_closed(),
        "switching away from Conversation must cancel active Classic synthesis"
    );
    assert!(
        !rt.state
            .transcript_display
            .messages
            .speech
            .has_active_or_queued(),
        "switching away from Conversation must stop Classic audio playback"
    );
}
