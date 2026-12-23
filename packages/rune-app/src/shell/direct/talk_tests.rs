use std::sync::{Arc, atomic::Ordering};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use codenomad_client::{
    bounded,
    direct::MessageKind,
    live_voice::{LiveVoiceClientMessage, LiveVoiceEngine, LiveVoiceSocket},
};
use rune::Runtime;

use super::{
    read::{Piece, Source},
    talk::{self, Talk},
    talk_engine::send_win_h,
    tests::{agent_msg, desktop_runtime, make_thread},
    *,
};
use crate::{
    composer::live_voice::{self, LivePhase, Owner},
    platform::speech::{
        SystemDictation,
        capture::mock_capture,
        choice::Listener,
        live_audio::{self, LiveAudioEvent, test_mock},
        playback::mock_playback,
    },
};

const THREAD: &str = "dth_talk";

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
}

fn thread(messages: &[&str]) -> DirectThread {
    let messages = messages
        .iter()
        .map(|id| agent_msg(THREAD, id, MessageKind::Update, id, vec![], None))
        .collect();
    make_thread(THREAD, "Talk", 0, messages)
}

/// An open thread with the microphone on and no reading voice, so what is queued stays queued.
fn talking() -> (
    Runtime<State>,
    test_mock::LiveAudioMockGuard,
    test_mock::MockLiveAudioState,
) {
    let mut rt = desktop_runtime((1100.0, 800.0));
    let (guard, mock) = test_mock::install_mock();
    let audio = live_audio::start_live_audio(16_000, 24_000, false, Arc::new(|| {})).unwrap();
    rt.update(|s, _| {
        s.shell.direct.opened = true;
        s.shell.direct.view = View::Thread(THREAD.into());
        s.shell
            .direct
            .details
            .insert(THREAD.into(), thread(&["before"]));
        let mut talk = Talk::new(THREAD.into());
        talk.audio = Some(audio);
        s.shell.direct.talk = Some(Box::new(talk));
    });
    rt.update_if(poll);
    (rt, guard, mock)
}

fn say(rt: &mut Runtime<State>, words: &str) {
    rt.update(|s, _| s.shell.direct.talk.as_mut().unwrap().words = words.into());
}

#[test]
fn words_are_sent_as_said_and_stay_in_the_field_until_delivered() {
    let (mut rt, _guard, _mock) = talking();
    say(&mut rt, "ship it");
    rt.update_if(poll);
    let (_, request) = &rt.state.shell.direct.test_reply_requests[0];
    assert_eq!((request.text.as_str(), request.spoken), ("ship it", true));
    assert_eq!(rt.state.shell.direct.drafts[THREAD].text, "ship it");

    // Held while that reply is on its way.
    say(&mut rt, "and test it");
    rt.update_if(poll);
    assert_eq!(rt.state.shell.direct.test_reply_requests.len(), 1);
    let talk = rt.state.shell.direct.talk.as_ref().unwrap();
    assert_eq!(talk.words, "and test it");
}

#[test]
fn nothing_is_sent_after_escape() {
    let (mut rt, _guard, _mock) = talking();
    say(&mut rt, "never mind");
    rt.update(|s, _| assert!(talk::escape(s)));
    rt.update_if(poll);
    assert!(rt.state.shell.direct.test_reply_requests.is_empty());
    assert!(rt.state.shell.direct.talk.is_some());
}

#[test]
fn only_messages_after_the_tap_are_read() {
    let (mut rt, _guard, _mock) = talking();
    rt.update(|s, _| {
        s.shell
            .direct
            .details
            .insert(THREAD.into(), thread(&["before", "after"]));
    });
    rt.update_if(poll);
    let reading = &rt.state.shell.direct.talk.as_ref().unwrap().reading;
    assert_eq!(reading.queue, [("after".to_owned(), "after".to_owned())]);
}

/// Two seconds of audio.
fn piece(message: &str) -> Piece {
    Piece {
        message: message.into(),
        pcm: vec![0; 96_000],
        sent: 0,
    }
}

/// The piece at the head of the reading, and whether it is being heard.
fn head(rt: &Runtime<State>) -> Option<(&str, bool)> {
    let talk = rt.state.shell.direct.talk.as_ref().unwrap();
    let current = talk.reading.current.as_ref();
    current.map(|piece| (piece.message.as_str(), piece.sent > 0))
}

#[test]
fn a_noise_resumes_the_reading_and_words_drop_only_the_message_heard() {
    for (transcript, resumed) in [("...", "first"), ("stop", "second")] {
        let (mut rt, _guard, mock) = talking();
        rt.update(|s, _| {
            let talk = s.shell.direct.talk.as_mut().unwrap();
            talk.reading.current = Some(piece("first"));
            talk.reading.next = Some(piece("second"));
        });
        rt.update_if(poll);
        assert_eq!(head(&rt), Some(("first", true)));

        for _ in 0..20 {
            let chunk = LiveAudioEvent::InputPcm {
                pcm_base64: STANDARD.encode([0; 640]),
                rms: 0.5,
            };
            mock.event_tx.try_send(chunk).unwrap();
        }
        rt.update_if(poll);
        assert_eq!(mock.flush_count.load(Ordering::Acquire), 1);
        assert_eq!(head(&rt), Some(("first", false)));

        let (cancel, _) = bounded(1);
        let (done, replies) = bounded(1);
        done.try_send(Ok(transcript.to_owned())).unwrap();
        rt.update(|s, _| {
            let talk = s.shell.direct.talk.as_mut().unwrap();
            talk.detector.discard();
            talk.transcription = Some((cancel, replies));
        });
        rt.update_if(poll);
        if resumed == "second" {
            // Not started while the words are on their way.
            assert_eq!(rt.state.shell.direct.test_reply_requests.len(), 1);
            assert_eq!(head(&rt), Some(("second", false)));
            rt.update(|s, _| s.shell.direct.send_in_flight.clear());
            rt.update_if(poll);
        }
        assert_eq!(head(&rt), Some((resumed, true)));
    }
}

#[test]
fn words_not_sent_stay_in_their_thread_unless_escape_dropped_them() {
    for (escape, field) in [(false, "typed ship it"), (true, "typed")] {
        let (mut rt, _guard, _mock) = talking();
        say(&mut rt, "ship it");
        rt.update(|s, _| {
            *s.shell.direct.active_draft_mut() = TextEdit::new("typed");
            if escape {
                assert!(talk::escape(s));
            }
        });
        rt.update(back_to_inbox);
        rt.update_if(poll);
        assert_eq!(rt.state.shell.direct.drafts[THREAD].text, field);
    }
}

#[test]
fn delivery_takes_out_the_sent_text_under_the_caret_and_composition() {
    let pending = |followed| PendingDraftRetry {
        text: "ship it".into(),
        in_reply_to: None,
        source_ref: None,
        client_message_id: "sent".into(),
        followed,
    };
    // A new reply that begins like the sent one.
    let mut draft = TextEdit::new("ship it tomorrow");
    clear_sent(&mut draft, &pending(false));
    assert_eq!(draft.text, "ship it tomorrow");

    draft.focused = true;
    draft.set_caret("ship it tom".len());
    draft.ime(&rune::edit::Ime::Preedit("ni".into(), None, Vec::new()));
    clear_sent(&mut draft, &pending(true));
    assert_eq!((draft.text.as_str(), draft.focus), ("tomorrow", 3));
    assert!(draft.focused && draft.is_composing());
}

#[test]
fn words_kept_behind_a_reply_on_its_way_outlive_its_delivery() {
    let (mut rt, _guard, _mock) = talking();
    say(&mut rt, "ship it");
    rt.update_if(poll);
    say(&mut rt, "test it");
    let (answer, replies) = bounded(1);
    answer
        .try_send(Ok(ReplyResponse {
            thread: thread(&["before"]),
            message: agent_msg(THREAD, "done", MessageKind::Reply, "ok", vec![], None),
            deduplicated: false,
        }))
        .unwrap();
    rt.update(|s, tx| {
        stop_talking(s);
        assert_eq!(s.shell.direct.drafts[THREAD].text, "ship it test it");
        s.shell.direct.send_in_flight.get_mut(THREAD).unwrap().rx = replies;
        poll(s, tx);
    });
    assert_eq!(rt.state.shell.direct.drafts[THREAD].text, "test it");
}

#[test]
fn voice_typing_is_opened_once_and_only_in_the_window_of_the_tap() {
    for (front, sends) in [(Some(7), 1), (Some(8), 0), (None, 0)] {
        let (done, _sent) = bounded(1);
        // A modifier is held at the first two tries.
        let tries = std::cell::Cell::new(0);
        let send = || {
            tries.set(tries.get() + 1);
            (tries.get() > 2).then_some(true)
        };
        let opened = platform::block_on(send_win_h(&done, Some(7), || front, send));
        assert_eq!((opened, tries.get()), (sends == 1, 3 * sends), "{front:?}");
    }
}

#[test]
fn voice_typing_is_not_opened_for_a_talk_that_ended() {
    let mut rt = desktop_runtime((1100.0, 800.0));
    let (done, sent) = bounded(1);
    rt.update(|s, _| {
        let mut talk = Talk::new(THREAD.into());
        talk.win_h = Some(sent);
        s.shell.direct.talk = Some(Box::new(talk));
        stop_talking(s);
    });
    let send = || -> Option<bool> { panic!("sent after the talk ended") };
    assert!(!platform::block_on(send_win_h(
        &done,
        Some(7),
        || Some(7),
        send
    )));
}

#[test]
fn the_talk_ends_with_an_error_when_voice_typing_cannot_be_opened() {
    let mut rt = desktop_runtime((1100.0, 800.0));
    let (done, sent) = bounded(1);
    done.try_send(false).unwrap();
    rt.update(|s, _| {
        s.shell.direct.opened = true;
        s.shell.direct.view = View::Thread(THREAD.into());
        let mut talk = Talk::new(THREAD.into());
        talk.listener = Some(Listener::System(SystemDictation::VoiceTyping));
        talk.win_h = Some(sent);
        s.shell.direct.talk = Some(Box::new(talk));
    });
    rt.update_if(poll);
    assert!(rt.state.shell.direct.talk.is_none());
    let error = rt.state.shell.direct.send_error.as_ref().unwrap();
    assert_eq!(error.1, "promptInput.voiceInput.error.transcribe");
}

#[test]
fn nothing_is_read_over_unsent_text_while_windows_types() {
    let _speaker = mock_playback(true);
    let mut rt = desktop_runtime((1100.0, 800.0));
    rt.update(|s, _| {
        s.shell.direct.opened = true;
        s.shell.direct.view = View::Thread(THREAD.into());
        s.shell
            .direct
            .drafts
            .insert(THREAD.into(), TextEdit::new("unsent"));
        let mut talk = Talk::new(THREAD.into());
        talk.listener = Some(Listener::System(SystemDictation::VoiceTyping));
        talk.reading.voice = Some(Source::Device);
        talk.reading.current = Some(piece("unread"));
        s.shell.direct.talk = Some(Box::new(talk));
    });
    let playing = |rt: &mut Runtime<State>| {
        rt.update_if(poll);
        let talk = rt.state.shell.direct.talk.as_ref().unwrap();
        talk.reading.playing.is_some()
    };
    assert!(!playing(&mut rt));
    rt.update(|s, _| *s.shell.direct.active_draft_mut() = TextEdit::new(""));
    assert!(playing(&mut rt));
}

#[test]
fn leaving_the_thread_closes_the_microphone() {
    let (mut rt, _guard, _mock) = talking();
    rt.update(back_to_inbox);
    rt.update_if(poll);
    assert!(rt.state.shell.direct.talk.is_none());
}

#[test]
fn the_call_and_the_thread_voice_never_run_together() {
    // Device mocks are taken in this order everywhere: microphone, speaker, live stream.
    let _mic = mock_capture(true, None);
    let _speaker = mock_playback(true);
    let (mut rt, guard, _mock) = talking();
    let click = |rt: &mut Runtime<State>, key: &str| {
        settle(rt);
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing `{key}`"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        settle(rt);
    };
    click(&mut rt, "direct-call");
    assert!(rt.state.shell.direct.talk.is_none());

    let (_events, incoming) = bounded(1);
    let (outgoing, _sent) = bounded(8);
    // The mock is exclusive: release it before the call takes one.
    drop(guard);
    let (_guard, _) = test_mock::install_mock();
    let audio = live_audio::start_live_audio(16_000, 24_000, false, Arc::new(|| {})).unwrap();
    rt.update(|s, _| {
        live_voice::connect_test_socket(
            s,
            Owner::Direct,
            LiveVoiceEngine::GeminiLive,
            LiveVoiceSocket::from_test_channels(incoming, outgoing),
            audio,
            LiveVoiceClientMessage::StartDirect { conversation: None },
        );
    });
    click(&mut rt, "direct-talk");
    assert_eq!(rt.state.direct_call.phase(), LivePhase::Closed);
    assert!(rt.state.shell.direct.talk.is_some());
}
