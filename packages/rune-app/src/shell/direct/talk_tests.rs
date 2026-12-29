use std::sync::{Arc, atomic::Ordering};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use codenomad_client::{
    bounded,
    direct::MessageKind,
    live_voice::{LiveVoiceClientMessage, LiveVoiceEngine, LiveVoiceSocket},
    speech::SpeechApiError,
};
use rune::Runtime;

use super::{
    read::{Piece, Source, Synthesis},
    talk::{self, Talk},
    tests::{agent_msg, desktop_runtime, make_thread},
    *,
};
use crate::{
    composer::{
        live_voice::{self, LivePhase, LiveStopReason, Owner},
        speech::{Shortcut, try_shortcut},
    },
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

fn type_in(rt: &mut Runtime<State>, text: &str) {
    rt.update(|s, _| *s.shell.direct.active_draft_mut() = TextEdit::new(text));
}

/// The server takes the reply on its way. Until then only `talk::poll` runs: the whole `poll`
/// could already settle the real request, which fails at once without a server.
fn answer(rt: &mut Runtime<State>) {
    let (done, replies) = bounded(1);
    done.try_send(Ok(ReplyResponse {
        thread: thread(&["before"]),
        message: agent_msg(THREAD, "done", MessageKind::Reply, "ok", vec![], None),
        deduplicated: false,
    }))
    .unwrap();
    rt.update(|s, _| s.shell.direct.send_in_flight.get_mut(THREAD).unwrap().rx = replies);
}

#[test]
fn a_failed_spoken_send_puts_the_words_in_the_field() {
    for (typed, field) in [("", "ship it"), ("typed", "typed ship it")] {
        let (mut rt, _guard, _mock) = talking();
        type_in(&mut rt, typed);
        say(&mut rt, "ship it");
        rt.update_if(talk::poll);
        // The talk ends before the request does.
        let (_, replies) = bounded(1);
        rt.update(|s, _| {
            stop_talking(s);
            s.shell.direct.send_in_flight.get_mut(THREAD).unwrap().rx = replies;
        });
        rt.update_if(poll);
        assert_eq!(rt.state.shell.direct.drafts[THREAD].text, field);
        if typed.is_empty() {
            rt.update(submit_draft_reply);
            let sent = &rt.state.shell.direct.test_reply_requests;
            assert_eq!(sent[1].1.client_message_id, sent[0].1.client_message_id);
        }
    }
}

#[test]
fn words_are_sent_as_said_and_leave_the_typed_draft_alone() {
    let (mut rt, _guard, _mock) = talking();
    type_in(&mut rt, "typed");
    say(&mut rt, "ship it");
    rt.update_if(talk::poll);
    let (_, request) = &rt.state.shell.direct.test_reply_requests[0];
    assert_eq!((request.text.as_str(), request.spoken), ("ship it", true));
    answer(&mut rt);
    rt.update_if(poll);
    assert_eq!(rt.state.shell.direct.drafts[THREAD].text, "typed");

    // Held while a reply is on its way.
    say(&mut rt, "ship it");
    rt.update_if(talk::poll);
    say(&mut rt, "and test it");
    rt.update_if(talk::poll);
    assert_eq!(rt.state.shell.direct.test_reply_requests.len(), 2);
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
        synthesis: None,
        sent: 0,
    }
}

/// The piece at the head of the reading, and whether it is being heard.
fn head(rt: &Runtime<State>) -> Option<(&str, bool)> {
    let talk = rt.state.shell.direct.talk.as_ref().unwrap();
    let current = talk.reading.current.as_ref();
    current.map(|piece| {
        (
            piece.message.as_str(),
            !talk.reading.paused && piece.sent > 0,
        )
    })
}

#[test]
fn a_message_is_heard_while_the_rest_of_it_is_synthesized() {
    let (mut rt, _guard, _mock) = talking();
    let (cancel, _cancelled) = bounded(1);
    let (tx, audio) = bounded(4);
    rt.update(|s, _| {
        let reading = &mut s.shell.direct.talk.as_mut().unwrap().reading;
        reading.queue.push_back(("first".into(), "the end".into()));
        reading.current = Some(Piece {
            pcm: Vec::new(),
            synthesis: Some(Synthesis {
                _cancel: cancel,
                audio,
            }),
            ..piece("first")
        });
    });
    rt.update_if(poll);
    assert_eq!(head(&rt), Some(("first", false)));
    tx.try_send(Ok(vec![0; 24_000])).unwrap();
    rt.update_if(poll);
    assert_eq!(head(&rt), Some(("first", true)));

    // The rest is lost: what arrived is heard, and the message stops there.
    tx.try_send(Err(SpeechApiError::Failed)).unwrap();
    rt.update_if(poll);
    let reading = &rt.state.shell.direct.talk.as_ref().unwrap().reading;
    assert!(reading.queue.is_empty());
    assert_eq!(head(&rt), Some(("first", true)));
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
fn a_pause_mid_piece_resumes_without_restarting_from_zero() {
    let (mut rt, _guard, mock) = talking();
    rt.update(|s, _| {
        let talk = s.shell.direct.talk.as_mut().unwrap();
        talk.reading.current = Some(piece("first"));
    });
    rt.update_if(poll);
    assert_eq!(head(&rt), Some(("first", true)));

    // Pretend 600 ms of the first queued second have already played out of the speaker.
    rt.update(|s, _| {
        let reading = &mut s.shell.direct.talk.as_mut().unwrap().reading;
        reading.ends =
            Some(codenomad_client::runtime::Instant::now() + std::time::Duration::from_millis(400));
    });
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
    let paused_sent = rt
        .state
        .shell
        .direct
        .talk
        .as_ref()
        .unwrap()
        .reading
        .current
        .as_ref()
        .unwrap()
        .sent;
    assert!(
        (24_000..=36_000).contains(&paused_sent),
        "paused_sent={paused_sent}"
    );

    let (cancel, _) = bounded(1);
    let (done, replies) = bounded(1);
    done.try_send(Ok("...".to_owned())).unwrap();
    rt.update(|s, _| {
        let talk = s.shell.direct.talk.as_mut().unwrap();
        talk.detector.discard();
        talk.transcription = Some((cancel, replies));
    });
    rt.update_if(poll);
    assert_eq!(head(&rt), Some(("first", true)));
    let resumed_sent = rt
        .state
        .shell
        .direct
        .talk
        .as_ref()
        .unwrap()
        .reading
        .current
        .as_ref()
        .unwrap()
        .sent;
    assert!(
        resumed_sent >= paused_sent,
        "resumed_sent={resumed_sent} < paused_sent={paused_sent}"
    );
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

    // Words a failed spoken send put after typed ones, delivered after all.
    let mut draft = TextEdit::new("typed ship it");
    clear_sent(&mut draft, &pending(true));
    assert_eq!(draft.text, "typed");
}

#[test]
fn words_kept_behind_a_reply_on_its_way_outlive_its_delivery() {
    let (mut rt, _guard, _mock) = talking();
    type_in(&mut rt, "ship it");
    rt.update(submit_draft_reply);
    say(&mut rt, "test it");
    answer(&mut rt);
    rt.update(|s, tx| {
        stop_talking(s);
        assert_eq!(s.shell.direct.drafts[THREAD].text, "ship it test it");
        poll(s, tx);
    });
    assert_eq!(rt.state.shell.direct.drafts[THREAD].text, "test it");
}

#[test]
fn voice_typing_is_sent_by_polls_outside_a_frame_once_the_focus_had_time() {
    let mut rt = desktop_runtime((1100.0, 800.0));
    let (mut since, mut sent) = (None, 0);
    // `after` seconds later, whether the field is ready and a modifier held.
    let mut attempt = |after: f64, ready: bool, held: bool| {
        rt.frame(after);
        let mut step = None;
        rt.update(|_, tx| {
            let send = || {
                (!held).then(|| {
                    sent += 1;
                    true
                })
            };
            step = Some(try_shortcut(&mut since, tx, ready, send));
        });
        step.unwrap()
    };
    assert!(matches!(attempt(0.0, true, false), Shortcut::Waiting));
    assert!(matches!(attempt(0.05, true, false), Shortcut::Waiting));
    assert!(matches!(attempt(0.1, false, false), Shortcut::Waiting));
    assert!(matches!(attempt(0.5, true, true), Shortcut::Waiting));
    assert!(matches!(attempt(0.5, true, false), Shortcut::Sent(true)));
    assert!(matches!(attempt(1.0, true, false), Shortcut::GaveUp));
    assert_eq!(sent, 1);
}

#[test]
fn the_talk_ends_with_an_error_when_voice_typing_cannot_be_opened() {
    let mut rt = desktop_runtime((1100.0, 800.0));
    rt.update(|s, _| {
        s.shell.direct.opened = true;
        s.shell.direct.view = View::Thread(THREAD.into());
        let mut talk = Talk::new(THREAD.into());
        talk.listener = Some(Listener::System(SystemDictation::VoiceTyping));
        // Waited for longer than it would be.
        talk.win_h = Some(Some(-10.0));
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
fn a_press_without_a_microphone_says_so() {
    let _mic = mock_capture(false, None);
    let _speaker = mock_playback(true);
    let mut rt = desktop_runtime((1100.0, 800.0));
    let click = |rt: &mut Runtime<State>, key: &str| {
        settle(rt);
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing `{key}`"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        settle(rt);
    };
    rt.update(|s, _| s.shell.direct.opened = true);
    click(&mut rt, "direct-call");
    assert!(matches!(
        rt.state.direct_call.phase(),
        LivePhase::Ended(_, LiveStopReason::MicrophoneUnavailable)
    ));
    rt.update(|s, _| {
        s.shell.direct.view = View::Thread(THREAD.into());
        s.shell
            .direct
            .details
            .insert(THREAD.into(), thread(&["before"]));
    });
    click(&mut rt, "direct-talk");
    assert!(rt.state.shell.direct.talk.is_none());
    assert_eq!(
        rt.state.shell.direct.send_error,
        Some((THREAD.into(), "voice.microphone.unavailable"))
    );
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
    // Only the inbox has the call button, and going back to it ends the talk.
    rt.update(back_to_inbox);
    rt.update_if(poll);
    click(&mut rt, "direct-call");
    assert!(rt.state.shell.direct.talk.is_none());

    let (_events, incoming) = bounded(1);
    let (outgoing, _sent) = bounded(8);
    // The mock is exclusive: release it before the call takes one.
    drop(guard);
    let (_guard, _) = test_mock::install_mock();
    let audio = live_audio::start_live_audio(16_000, 24_000, false, Arc::new(|| {})).unwrap();
    rt.update(|s, _| {
        s.shell.direct.view = View::Thread(THREAD.into());
        live_voice::connect_test_socket(
            s,
            Owner::Direct,
            LiveVoiceEngine::GeminiLive,
            LiveVoiceSocket::from_test_channels(incoming, outgoing),
            audio,
            LiveVoiceClientMessage::StartDirect {
                conversation: None,
                memory: None,
            },
        );
    });
    click(&mut rt, "direct-talk");
    assert_eq!(rt.state.direct_call.phase(), LivePhase::Closed);
    assert!(rt.state.shell.direct.talk.is_some());
}

#[test]
fn settled_thread_and_reply_start_voice_typing_reading_on_the_same_poll() {
    let _speaker = mock_playback(true);
    let mut rt = desktop_runtime((1100.0, 800.0));
    rt.update(|s, _| {
        s.shell.direct.opened = true;
        s.shell.direct.view = View::Thread(THREAD.into());
        s.shell
            .direct
            .details
            .insert(THREAD.into(), thread(&["before"]));
        let mut talk = Talk::new(THREAD.into());
        talk.listener = Some(Listener::System(SystemDictation::VoiceTyping));
        s.shell.direct.talk = Some(Box::new(talk));
    });
    // First poll records `seen = {"before"}`.
    rt.update_if(poll);

    let (thread_tx, thread_rx) = bounded(1);
    thread_tx
        .try_send(Ok(thread(&["before", "after"])))
        .unwrap();
    rt.update(|s, _| {
        let generation = s.shell.direct.generation;
        let (cancel_tx, _cr) = bounded(1);
        s.shell.direct.thread_in_flight = Some(super::InFlightThread {
            generation,
            thread_id: THREAD.into(),
            rx: thread_rx,
            _cancel: cancel_tx,
        });
    });
    rt.update_if(poll);
    let talk = rt.state.shell.direct.talk.as_ref().unwrap();
    assert_eq!(
        talk.reading.queue,
        [("after".to_owned(), "after".to_owned())],
        "new message from thread_in_flight must be queued on the same poll"
    );

    // When a ready PCM piece waits behind an in-flight reply, settlement clears hold immediately.
    let (send_tx2, send_rx2) = bounded(1);
    send_tx2
        .try_send(Ok(ReplyResponse {
            thread: thread(&["before", "after"]),
            message: agent_msg(THREAD, "reply2", MessageKind::Reply, "ok", vec![], None),
            deduplicated: false,
        }))
        .unwrap();
    rt.update(|s, _| {
        let talk = s.shell.direct.talk.as_mut().unwrap();
        talk.reading.voice = Some(Source::Device);
        talk.reading.queue.clear();
        talk.reading.current = Some(piece("after"));
        let generation = s.shell.direct.generation;
        s.shell.direct.send_in_flight.insert(
            THREAD.into(),
            super::InFlightSend {
                generation,
                client_message_id: "cid-2".into(),
                draft_text: None,
                choice_key: None,
                spoken: None,
                rx: send_rx2,
            },
        );
    });
    rt.update_if(poll);
    assert!(
        rt.state
            .shell
            .direct
            .talk
            .as_ref()
            .unwrap()
            .reading
            .playing
            .is_some(),
        "playback must start on the same poll that drained send_in_flight"
    );
}
