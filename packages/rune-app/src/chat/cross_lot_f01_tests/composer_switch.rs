//! Scenario 1 (C01 + C05 + C03): editing text/attachments during dictation, Live Voice,
//! paste, or active recall, followed by cold A -> B -> A and `same_checkout` session switches.

use codenomad_client::{
    bounded, live_voice::LiveVoiceClientMessage, settings::speech::VoiceConversationEngine,
};
use rune::{Env, Runtime, Tx, edit::TextEdit};
use serde_json::json;

use super::{
    sample_device_attachment, sample_speech_caps, setup_two_session_workspace,
    start_test_live_voice,
};
use crate::{
    Phase,
    composer::{clipboard, device, live_voice, recall, speech, view},
    platform::speech::{
        DictationRoute, capture::mock_capture, live_audio, mock_dictation_route,
        playback::mock_playback,
    },
    transport::Command,
    workspace::memory_budget::Limits,
};

#[test]
fn edit_and_attachment_during_dictation_then_cold_switch_aba_preserves_fresh_draft_and_drops_stale_transcript()
 {
    let (mut s, b_a, mut b_b_cold) = setup_two_session_workspace();
    // Different checkout directory forces a cold (!same_checkout) session switch.
    b_b_cold.session_directory = Some("/other-worktree".into());
    assert!(!b_a.same_checkout(&b_b_cold));

    crate::settings::fixture_settings(&mut s, json!({ "showPromptVoiceInput": true }));
    s.composer.voice.mode = speech::Mode::Dictation;
    s.composer
        .voice
        .fixture_capabilities_for_backend(&b_a, sample_speech_caps());

    let mut tx = Tx::default();
    s.draft = TextEdit::new("draft A");
    s.draft.set_caret(7);
    let att_a = sample_device_attachment("spec.txt", b"session-a-bytes");
    assert!(s.composer.draft.attach(att_a.clone()));
    crate::workspace::capture(&mut s);

    // Start in-flight dictation on A, then edit text and selection before switching away.
    let (trans_tx, trans_rx) = bounded::<Result<String, &'static str>>(1);
    let cancelled = speech::fixture_transcribing(&mut s, trans_rx);
    s.draft.insert(" edited");
    s.draft.set_selection(0, 7);
    view::changed(&mut s, &mut tx);
    assert_eq!(s.draft.text, "draft A edited");
    assert_eq!(s.draft.range(), (0, 7));

    // Cold switch A -> B must cancel in-flight dictation and persist A's edited draft & attachment.
    crate::launcher::bind_for_test(
        &mut s,
        b_b_cold.clone(),
        "Session B".into(),
        None,
        "wt-b",
        &mut tx,
    );
    assert!(cancelled.is_closed());
    assert_eq!(crate::workspace::active_session(&s), Some("ses-b"));
    assert!(s.draft.text.is_empty());
    assert!(s.composer.draft.attachments.is_empty());

    // Late transcription arriving after A -> B must not touch B.
    let _ = trans_tx.try_send(Ok("stale dictation from A".into()));
    let _ = speech::poll(&mut s, &mut tx);
    assert!(s.draft.text.is_empty());
    assert_eq!(speech::recovered_transcript(&s), None);

    // Prepare a distinct draft on B, then switch back B -> A.
    s.composer.picker.bind(b_b_cold);
    s.phase = Phase::Ready;
    s.stream_offline = false;
    s.draft = TextEdit::new("draft B");
    view::changed(&mut s, &mut tx);

    crate::launcher::bind_for_test(
        &mut s,
        b_a.clone(),
        "Session A".into(),
        None,
        "root",
        &mut tx,
    );
    assert_eq!(crate::workspace::active_session(&s), Some("ses-a"));
    assert_eq!(s.draft.text, "draft A edited");
    assert_eq!(s.composer.draft.attachments, vec![att_a]);
    assert_eq!(speech::recovered_transcript(&s), None);

    // Sending on A delivers exact text and attachment to session A's command pipe.
    let (cmd_tx, cmd_rx) = bounded(4);
    s.commands = Some(cmd_tx);
    s.composer.picker.bind(b_a.clone());
    s.composer.picker.set_attachments_supported(true);
    s.phase = Phase::Ready;
    s.stream_offline = false;
    crate::composer::send(&mut s, &mut tx, false);
    let Command::Prompt(prompt) = cmd_rx.try_recv().expect("prompt sent to A") else {
        panic!("expected prompt command");
    };
    assert_eq!(prompt.text, "draft A edited");
    assert_eq!(prompt.files.len(), 1);
    assert_eq!(
        s.transcript_display.scope().map(|(_, _, ses)| ses),
        Some("ses-a")
    );
}

#[test]
fn live_voice_during_same_checkout_switch_sends_stop_and_keeps_recipient_and_draft_isolated() {
    let _mic = mock_capture(true, None);
    let _route = mock_dictation_route(DictationRoute::Api);
    let _pb = mock_playback(true);
    let (_audio_guard, _mock_audio) = live_audio::test_mock::install_mock();

    let (mut s, b_a, b_b) = setup_two_session_workspace();
    crate::settings::fixture_settings(&mut s, json!({ "showPromptVoiceInput": true }));
    s.composer.voice.mode = speech::Mode::Conversation;
    s.composer
        .voice
        .fixture_capabilities_for_backend(&b_a, sample_speech_caps());
    s.composer
        .live_voice
        .fixture_engine_for_backend(&b_a, VoiceConversationEngine::OpenAiRealtime);

    let mut tx = Tx::default();
    let (_events_tx, out_rx) = start_test_live_voice(&mut s);
    assert!(s.composer.live_voice.is_running());

    // Edit text and attach a file on A while Live Voice is running.
    s.draft = TextEdit::new("live voice draft A");
    let att_a = sample_device_attachment("voice-note.txt", b"note-a");
    assert!(s.composer.draft.attach(att_a.clone()));
    view::changed(&mut s, &mut tx);

    // Same-checkout switch A -> B must emit Stop and close the socket cleanly, never leaking LiveVoice to B.
    crate::launcher::bind_for_test(
        &mut s,
        b_b.clone(),
        "Session B".into(),
        None,
        "root",
        &mut tx,
    );
    assert_eq!(
        out_rx.try_recv().ok(),
        Some(LiveVoiceClientMessage::Stop.to_json_string())
    );
    assert!(out_rx.is_closed());
    assert_eq!(s.composer.live_voice.phase(), live_voice::LivePhase::Closed);
    assert_eq!(crate::workspace::active_session(&s), Some("ses-b"));
    assert!(s.draft.text.is_empty());
    assert!(s.composer.draft.attachments.is_empty());

    // Return B -> A on same_checkout: A's exact text and attachment return intact.
    s.phase = Phase::Ready;
    s.stream_offline = false;
    crate::launcher::bind_for_test(&mut s, b_a, "Session A".into(), None, "root", &mut tx);
    assert_eq!(crate::workspace::active_session(&s), Some("ses-a"));
    assert_eq!(s.draft.text, "live voice draft A");
    assert_eq!(s.composer.draft.attachments, vec![att_a]);
}

#[test]
fn pending_clipboard_and_device_paste_cancelled_on_session_switch_without_corrupting_target() {
    let (mut s, b_a, b_b) = setup_two_session_workspace();
    s.draft = TextEdit::new("base A");
    s.draft.set_caret(6);
    crate::workspace::capture(&mut s);

    let mut rt = Runtime::new(s, crate::view, (900.0, 600.0), Env::new(false, 1.0));
    let clipboard_mem = rune::clipboard::memory();
    clipboard_mem.set_text("STALE_PASTE_FROM_A");
    rt.use_clipboard(&clipboard_mem);
    rt.frame(0.0);

    // Start async clipboard read on A, edit A before completion, then switch A -> B before frame drains.
    rt.update(|s, tx| {
        clipboard::request(s, tx);
        assert!(s.composer.device.busy());
        s.draft.insert("!");
        view::changed(s, tx);
        crate::launcher::bind_for_test(s, b_b.clone(), "Session B".into(), None, "root", tx);
        assert!(!s.composer.device.busy());
    });
    // Frame runs the deferred clipboard callback from A; it must be ignored on B.
    rt.frame(0.0);
    assert_eq!(crate::workspace::active_session(&rt.state), Some("ses-b"));
    assert!(rt.state.draft.text.is_empty());
    assert!(rt.state.composer.draft.attachments.is_empty());

    // Verify a queued device offer on B is also cancelled when switching back B -> A.
    rt.update(|s, tx| {
        s.phase = Phase::Ready;
        s.stream_offline = false;
        s.composer.picker.set_attachments_supported(true);
        let png = [
            137u8, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1,
        ];
        device::enqueue(
            s,
            [device::Offer {
                name: "stale.png".into(),
                mime: "image/png".into(),
                source: crate::platform::device_picker::Source::Png(
                    rune::clipboard::ClipboardImage::from_png(png.as_slice()).unwrap(),
                ),
            }],
        );
        assert!(s.composer.device.busy());
        crate::launcher::bind_for_test(s, b_a, "Session A".into(), None, "root", tx);
        assert!(!s.composer.device.busy());
        let _ = device::poll(s, tx);
    });
    assert_eq!(crate::workspace::active_session(&rt.state), Some("ses-a"));
    assert_eq!(rt.state.draft.text, "base A!");
    assert!(rt.state.composer.draft.attachments.is_empty());
}

#[test]
fn edit_during_active_recall_then_same_checkout_aba_preserves_fresh_draft_attachments_and_selection()
 {
    let (mut s, b_a, b_b) = setup_two_session_workspace();
    let mut tx = Tx::default();

    // Record an older prompt on A, then prepare a fresh draft + attachment + explicit selection.
    s.draft = TextEdit::new("older prompt A");
    assert!(recall::fixture_record(
        &mut s,
        "older prompt A".into(),
        false,
        Limits::DEFAULT,
    ));

    let att_a = sample_device_attachment("fresh-a.txt", b"fresh-attachment-a");
    s.draft = TextEdit::new("fresh draft A");
    s.draft.set_selection(0, 5);
    assert!(s.composer.draft.attach(att_a.clone()));
    crate::workspace::capture(&mut s);

    // Step into recall and edit the recalled text; fresh draft must stay protected behind recall.
    assert!(recall::step(&mut s, true, true, &mut tx));
    assert!(recall::is_active(&s));
    assert_eq!(s.draft.text, "older prompt A");
    s.draft.insert(" temp-edit");
    view::changed(&mut s, &mut tx);
    assert_eq!(recall::fresh(&s).0.text, "fresh draft A");
    assert_eq!(recall::fresh(&s).1.attachments, vec![att_a.clone()]);

    // Same-checkout switch A -> B restores A's fresh draft before capturing, and clears recall on B.
    crate::launcher::bind_for_test(
        &mut s,
        b_b.clone(),
        "Session B".into(),
        None,
        "root",
        &mut tx,
    );
    assert_eq!(crate::workspace::active_session(&s), Some("ses-b"));
    assert!(!recall::is_active(&s));
    assert!(s.draft.text.is_empty());
    assert!(s.composer.draft.attachments.is_empty());

    // Return B -> A: fresh draft and attachment survive, without the temporary recalled edit.
    s.phase = Phase::Ready;
    s.stream_offline = false;
    crate::launcher::bind_for_test(&mut s, b_a, "Session A".into(), None, "root", &mut tx);
    assert_eq!(crate::workspace::active_session(&s), Some("ses-a"));
    assert!(!recall::is_active(&s));
    assert_eq!(s.draft.text, "fresh draft A");
    assert_eq!(s.composer.draft.attachments, vec![att_a]);
}
