//! Scenario 3 (C02 + C06 + C01 + C05): connection loss / pairing loss / access recovery
//! during directed jump, timeline search, dictation/recall, or in-flight prompt, verifying
//! exact passage, selection, text, attachments, recipient, and single-action execution.

use codenomad_client::{
    bounded, live_voice::LiveVoiceClientMessage, settings::speech::VoiceConversationEngine,
    transport::Authentication,
};
use rune::{Tx, edit::TextEdit};
use serde_json::json;

use super::{
    sample_device_attachment, sample_question_form, sample_rows, sample_speech_caps,
    setup_two_session_workspace, start_test_live_voice,
};
use crate::{
    Phase,
    backend::Backend,
    chat::{
        events::{connection::on_pairing_lost, poll_chat},
        reader::Reader,
        reading::Bookmark,
    },
    composer::{live_voice, speech},
    platform::speech::{
        DictationRoute, capture::mock_capture, live_audio, mock_dictation_route,
        playback::mock_playback,
    },
    timeline::{Timeline, search},
    transport::{Command, Event, PromptOutcome},
};

#[test]
fn stale_auth_required_from_replaced_connection_preserves_timeline_warm_preview_and_form_drafts() {
    let (mut s, b_a, _b_b) = setup_two_session_workspace();
    let stale_backend = Backend::unauthenticated("http://127.0.0.1:10/").unwrap();
    let renewed_backend = Backend::unauthenticated("http://127.0.0.1:11/").unwrap();
    assert!(
        !renewed_backend
            .client
            .same_connection(&stale_backend.client)
    );

    if let Some(l) = s.screen.launcher_mut() {
        l.connection = Some(renewed_backend);
    }

    // Seed warm transcript cache, saved form draft, and online timeline state.
    let rows = sample_rows("msg", 4);
    s.session_snapshots
        .fixture_save_warm(&b_a.workspace, &b_a.session, &rows);
    assert!(s.session_snapshots.retained_bytes() > 0);

    let (handle, _jobs, _keep) = crate::agent::Handle::test_with_jobs();
    let mut agent = crate::agent::Ui::new(handle);
    agent.test_apply_forms(vec![sample_question_form("form-1")]);
    agent
        .drafts
        .get_mut(&("form-1".into(), "color".into()))
        .unwrap()
        .choose_option("Bleu");
    s.saved_form_drafts
        .save(&b_a.base, &b_a.workspace, &b_a.session, &agent);

    crate::timeline::observe(&mut s, &Event::Connected(b_a.clone()));
    crate::timeline::first_window_visible(&mut s);
    assert!(s.transcript_display.timeline.is_online());

    // Deliver a stale Event::AuthenticationRequired belonging to the already-replaced connection.
    let (ev_tx, ev_rx) = bounded(4);
    s.incoming = Some(ev_rx);
    ev_tx
        .try_send(Event::AuthenticationRequired(Authentication {
            backend: stale_backend,
            confirmed: true,
        }))
        .unwrap();
    assert!(!poll_chat(&mut s, 8));

    // None of the live session state, timeline online authority, warm cache, or saved form drafts may be disturbed.
    assert!(!s.screen.is_launcher());
    assert!(!s.stream_offline);
    assert!(s.conversation_stream_connected);
    assert_eq!(s.phase, Phase::Ready);
    assert!(s.transcript_display.timeline.is_online());
    assert!(s.session_snapshots.retained_bytes() > 0);
    assert!(
        s.saved_form_drafts
            .take(&b_a.base, &b_a.workspace, &b_a.session)
            .is_some()
    );
}

#[test]
fn pairing_loss_cancels_dictation_live_voice_paste_and_search_while_preserving_draft_and_reading_recovery()
 {
    let _mic = mock_capture(true, None);
    let _route = mock_dictation_route(DictationRoute::Api);
    let _pb = mock_playback(true);
    let (_audio_guard, _mock_audio) = live_audio::test_mock::install_mock();

    let (mut s, b_a, _b_b) = setup_two_session_workspace();
    crate::settings::fixture_settings(&mut s, json!({ "showPromptVoiceInput": true }));
    s.composer.voice.mode = speech::Mode::Dictation;
    s.composer
        .voice
        .fixture_capabilities_for_backend(&b_a, sample_speech_caps());
    s.composer
        .live_voice
        .fixture_engine_for_backend(&b_a, VoiceConversationEngine::OpenAiRealtime);

    // Prepare user draft + attachment + selection + active dictation + active live voice + search + warm cache.
    s.draft = TextEdit::new("keep my typed prompt");
    s.draft.set_selection(5, 7);
    let att = sample_device_attachment("diagram.txt", b"diagram-bytes");
    assert!(s.composer.draft.attach(att.clone()));

    let (_trans_tx, trans_rx) = bounded::<Result<String, &'static str>>(1);
    let dictation_cancelled = speech::fixture_transcribing(&mut s, trans_rx);
    let (_lv_ev_tx, lv_out_rx) = start_test_live_voice(&mut s);
    s.session_snapshots
        .fixture_save_warm(&b_a.workspace, &b_a.session, &sample_rows("warm", 3));
    Timeline::fixture_search_result(&mut s, 3);
    s.transcript_display
        .reading_mut()
        .arm_deferred_passage(("warm-01".into(), -10.0));

    // Lose Web pairing: active voice/paste gestures, search, deferred passage, and stale warm cache must cancel,
    // while typed text, selection, and attachments survive for after access recovery.
    on_pairing_lost(&mut s);

    assert!(dictation_cancelled.is_closed());
    assert!(!s.composer.voice.is_transcribing());
    assert_eq!(
        lv_out_rx.try_recv().ok(),
        Some(LiveVoiceClientMessage::Stop.to_json_string())
    );
    assert!(lv_out_rx.is_closed());
    assert_eq!(s.composer.live_voice.phase(), live_voice::LivePhase::Closed);
    assert!(!s.composer.device.busy());
    assert_eq!(s.session_snapshots.retained_bytes(), 0);
    assert!(s.transcript_display.reading().deferred_passage.is_none());
    assert!(!s.transcript_display.timeline.is_online());

    // Typed text, selection, and attachments remain exact.
    assert_eq!(s.draft.text, "keep my typed prompt");
    assert_eq!(s.draft.range(), (5, 7));
    assert_eq!(s.composer.draft.attachments, vec![att]);
    search::close(&mut s);
}

#[test]
fn connection_loss_during_directed_jump_and_search_recovers_reading_passage_and_selection() {
    let (mut s, b_a, _b_b) = setup_two_session_workspace();
    let mut tx = Tx::default();

    let (mut reader, _lane) = Reader::fixture_open();
    reader.install(false);
    s.reader = Some(reader);
    s.messages = sample_rows("turn", 10);
    s.transcript_display.messages.admit_window(&s.messages);
    crate::timeline::observe(&mut s, &Event::Connected(b_a.clone()));
    crate::timeline::first_window_visible(&mut s);
    assert!(s.transcript_display.timeline.is_online());

    // Arm an in-flight off-window directed jump and deferred passage, then lose the link.
    let (cmd_tx, cmd_rx) = bounded(4);
    s.commands = Some(cmd_tx);
    Timeline::fixture_search_result(&mut s, 4);
    Timeline::fixture_seek_message(&mut s, "older-turn-00", &mut tx);
    let Command::Anchor(jump_cmd) = cmd_rx.try_recv().expect("anchor jump dispatched") else {
        panic!("expected anchor jump command");
    };
    assert_eq!(jump_cmd.message, "older-turn-00");
    assert!(s.transcript_display.timeline.has_pending_jump());
    s.transcript_display
        .reading_mut()
        .arm_deferred_passage(("turn-02".into(), -14.0));

    let (ev_tx, ev_rx) = bounded(8);
    s.incoming = Some(ev_rx);
    ev_tx.try_send(Event::ConnectionLost).unwrap();
    assert!(poll_chat(&mut s, 8));
    assert!(jump_cmd.cancelled.is_closed());
    assert!(s.stream_offline);
    assert!(!s.transcript_display.timeline.is_online());
    assert!(!s.transcript_display.timeline.has_pending_jump());
    assert!(matches!(s.phase, Phase::StreamDisconnected { .. }));

    // Reconnect and restore the exact reading bookmark without stale jump interference.
    let target_bookmark = Bookmark::Message {
        id: "turn-04".into(),
        offset: -12.0,
    };
    s.reader
        .as_mut()
        .unwrap()
        .anchor_in_place(target_bookmark.clone());
    ev_tx.try_send(Event::UpstreamReady).unwrap();
    ev_tx.try_send(Event::AgentHint(true)).unwrap();
    assert!(poll_chat(&mut s, 8));
    assert!(!s.stream_offline);
    assert_eq!(s.phase, Phase::Ready);
    assert!(crate::chat::reader::renderer_ready(&mut s, &mut tx));
    assert_eq!(
        s.transcript_display.reading().bookmark(false),
        target_bookmark
    );
    assert_eq!(
        s.transcript_display.scope().map(|(_, _, ses)| ses),
        Some("ses-a")
    );
    search::close(&mut s);
}

#[test]
fn disconnect_during_in_flight_prompt_and_reconnect_settles_once_without_duplicate_send() {
    let (mut s, b_a, _b_b) = setup_two_session_workspace();
    let mut tx = Tx::default();

    let (cmd_tx, cmd_rx) = bounded(4);
    let (ev_tx, ev_rx) = bounded(16);
    s.commands = Some(cmd_tx);
    s.incoming = Some(ev_rx);
    let (mut reader, _lane) = Reader::fixture_open();
    reader.install(false);
    s.reader = Some(reader);
    s.messages = sample_rows("hist", 2);

    // Prepare exact text and attachment, then submit once.
    let att = sample_device_attachment("patch.diff", b"diff --git a/x b/x");
    s.draft = TextEdit::new("ship exactly once");
    assert!(s.composer.draft.attach(att.clone()));
    crate::composer::send(&mut s, &mut tx, false);
    assert!(s.composer.pending());
    assert!(s.draft.text.is_empty());

    let Command::Prompt(first_cmd) = cmd_rx.try_recv().expect("single prompt dispatched") else {
        panic!("expected prompt command");
    };
    let attempted_id = first_cmd.id.clone().expect("prompt id");
    assert_eq!(first_cmd.text, "ship exactly once");
    assert_eq!(first_cmd.files.len(), 1);
    assert!(cmd_rx.try_recv().is_err(), "must dispatch only once");

    // Link drops before server receipt arrives -> prompt becomes unconfirmed and blocks duplicate sends.
    ev_tx.try_send(Event::ConnectionLost).unwrap();
    assert!(poll_chat(&mut s, 8));
    crate::composer::acknowledge(&mut s, &attempted_id, PromptOutcome::Unconfirmed);
    assert!(!s.composer.pending());
    assert_eq!(s.composer.unconfirmed_id(), Some(attempted_id.as_str()));
    assert_eq!(s.draft.text, "ship exactly once");
    assert_eq!(s.composer.draft.attachments, vec![att]);
    assert!(!crate::composer::can_send(&s));

    // Attempting to send again while unconfirmed must never dispatch a second command.
    crate::composer::send(&mut s, &mut tx, false);
    assert!(cmd_rx.try_recv().is_err(), "duplicate send must be blocked");

    // Reconnect and receive authoritative transcript row carrying the confirmed prompt ID.
    let confirmed_row = crate::history::decode_message(&json!({
        "id": attempted_id,
        "type": "user",
        "text": "ship exactly once",
    }))
    .unwrap();
    ev_tx.try_send(Event::UpstreamReady).unwrap();
    ev_tx.try_send(Event::Message(confirmed_row)).unwrap();
    assert!(poll_chat(&mut s, 8));
    crate::composer::reconcile(&mut s);

    // The single action is settled, restored duplicate draft is cleared, recipient stays ses-a, and no second send occurred.
    assert!(s.composer.unconfirmed_id().is_none());
    assert!(s.draft.text.is_empty());
    assert!(s.composer.draft.attachments.is_empty());
    assert!(
        cmd_rx.try_recv().is_err(),
        "action must happen exactly once"
    );
    assert_eq!(
        s.transcript_display.scope().map(|(_, _, ses)| ses),
        Some(b_a.session.as_str())
    );
}
