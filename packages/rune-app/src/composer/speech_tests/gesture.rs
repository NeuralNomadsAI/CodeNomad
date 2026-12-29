//! Tap or hold, send and Escape, on the microphone and its shortcut.
use super::*;
use crate::platform::speech::{SystemDictation, mock_system_dictation};
use crate::transport::Command;
use codenomad_client::Receiver;

fn tap(rt: &mut Runtime<State>) {
    let (x, y) = rt.find("composer-voice").expect("voice button");
    rt.pointer_down(x, y);
    rt.frame(0.02);
    rt.pointer_up(x, y);
    rt.frame(0.02);
}

fn press(rt: &mut Runtime<State>, key: Key, mods: Mods) {
    rt.key(KeyEvent { key, mods });
    rt.frame(0.02);
}

/// A runtime with the composer focused over `draft`, and what it sends.
fn sending_runtime(base: &str, draft: &str) -> (Runtime<State>, Receiver<Command>) {
    let mut rt = ready_dictation_runtime(base);
    let (sender, receiver) = bounded(4);
    let draft = draft.to_owned();
    rt.update(|s, tx| {
        s.commands = Some(sender);
        s.draft = rune::edit::TextEdit::new(&draft);
        s.draft.set_caret(draft.len());
        tx.focus("composer", false);
    });
    rt.frame(0.02);
    (rt, receiver)
}

fn prompts(receiver: &Receiver<Command>) -> Vec<String> {
    std::iter::from_fn(|| receiver.try_recv().ok())
        .filter_map(|command| match command {
            Command::Prompt(prompt) => Some(prompt.text),
            _ => None,
        })
        .collect()
}

#[test]
fn a_tap_dictates_hands_free_until_the_next_press() {
    let (base, hits) = spawn_transcribe_mock(1, "hands free");
    let _mic = mock_capture(true, Some(Ok(sample_audio())));
    let _route = mock_dictation_route(DictationRoute::Api);
    let mut rt = ready_dictation_runtime(&base);

    tap(&mut rt);
    assert!(rt.state.composer.voice.is_recording());
    // Keyboard focus moving elsewhere keeps it running.
    rt.update(|_, tx| tx.focus("composer-voice", true));
    rt.frame(0.02);
    rt.update(|_, tx| tx.focus("composer", false));
    rt.frame(0.02);
    assert!(rt.state.composer.voice.is_recording());

    tap(&mut rt);
    wait_until(&mut rt, |s| s.draft.text == "hands free");
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

#[test]
fn the_shortcut_taps_and_holds_like_the_microphone() {
    let mods = Mods {
        ctrl: !cfg!(target_os = "macos"),
        cmd: true,
        logo: cfg!(target_os = "macos"),
        shift: true,
        alt: false,
    };
    let chord = KeyEvent {
        key: Key::Command('d'),
        mods,
    };
    let (base, _hits) = spawn_transcribe_mock(1, "tapped");
    let _mic = mock_capture(true, Some(Ok(sample_audio())));
    let _route = mock_dictation_route(DictationRoute::Api);
    let mut rt = ready_dictation_runtime(&base);
    rt.on_key = Some(crate::shell::keys);
    rt.update(|s, _| s.composer.voice.mode = Mode::Off);
    rt.frame(0.02);

    rt.key(chord.clone());
    rt.frame(0.02);
    assert_eq!(rt.state.composer.voice.mode, Mode::Dictation);
    rt.key_up(chord.clone());
    rt.frame(0.02);
    assert!(
        rt.state.composer.voice.is_recording(),
        "a tap keeps recording"
    );
    // The second press stops at once.
    rt.key(chord.clone());
    wait_until(&mut rt, |s| s.draft.text == "tapped");
    rt.key_up(chord.clone());

    drop(_route);
    drop(_mic);
    let (base, _hits) = spawn_transcribe_mock(1, "held");
    let _mic = mock_capture(true, Some(Ok(sample_audio())));
    let _route = mock_dictation_route(DictationRoute::Api);
    let mut rt = ready_dictation_runtime(&base);
    rt.on_key = Some(crate::shell::keys);
    rt.key(chord.clone());
    rt.frame(0.02);
    rt.update(|s, _| age_hold_for_test(s));
    // The modifiers may come up before the key.
    rt.key_up(KeyEvent {
        key: Key::Text("d".into()),
        mods: Mods::default(),
    });
    wait_until(&mut rt, |s| s.draft.text == "held");
}

#[test]
fn a_shortcut_released_after_send_starts_nothing() {
    let mods = Mods {
        ctrl: !cfg!(target_os = "macos"),
        cmd: true,
        logo: cfg!(target_os = "macos"),
        shift: true,
        alt: false,
    };
    let chord = KeyEvent {
        key: Key::Command('d'),
        mods,
    };
    let (base, _hits) = spawn_transcribe_mock(1, "unused");
    let (_mic, events, _stop) = mock_deferred_capture();
    let route = mock_dictation_route(DictationRoute::Api);
    let (mut rt, _sent) = sending_runtime(&base, "");
    rt.on_key = Some(crate::shell::keys);
    rt.key(chord.clone());
    rt.frame(0.02);
    events.try_send(CaptureEvent::Started).expect("started");
    rt.frame(0.02);
    press(&mut rt, Key::Enter, Mods::default());
    // The engine changed meanwhile: a release taken for a click would send Win+H, which fails here.
    drop(route);
    let _route = mock_dictation_route(DictationRoute::System);
    let _system = mock_system_dictation(SystemDictation::VoiceTyping);
    rt.key_up(chord);
    for _ in 0..8 {
        rt.frame(0.02);
    }
    assert!(rt.find("composer-voice-error").is_none());
}

#[test]
fn send_while_listening_sends_the_words_once() {
    for by_button in [false, true] {
        let (base, _hits) = spawn_transcribe_mock(1, "spoken and sent");
        let _mic = mock_capture(true, Some(Ok(sample_audio())));
        let _route = mock_dictation_route(DictationRoute::Api);
        let draft = if by_button { "" } else { "Note:" };
        let (mut rt, sent) = sending_runtime(&base, draft);
        tap(&mut rt);
        if by_button {
            // Enabled over an empty draft while listening.
            click(&mut rt, "send");
        } else {
            press(&mut rt, Key::Enter, Mods::default());
            press(&mut rt, Key::Enter, Mods::default());
        }
        let mut got = Vec::new();
        wait_until(&mut rt, |_| {
            got.extend(prompts(&sent));
            !got.is_empty()
        });
        let expected = if by_button {
            "spoken and sent"
        } else {
            "Note: spoken and sent"
        };
        assert_eq!(got, [expected]);
        assert!(rt.state.draft.text.is_empty());
    }
}

#[test]
fn nothing_is_sent_after_a_draft_change_or_a_conversation_switch() {
    let (base, _hits) = spawn_transcribe_mock(1, "kept aside");
    let _mic = mock_capture(true, Some(Ok(sample_audio())));
    let _route = mock_dictation_route(DictationRoute::Api);
    let (mut rt, sent) = sending_runtime(&base, "Before");
    tap(&mut rt);
    rt.update(|s, _| s.draft.insert(" typed"));
    rt.frame(0.02);
    press(&mut rt, Key::Enter, Mods::default());
    wait_until(&mut rt, |s| recovered_transcript(s) == Some("kept aside"));
    assert_eq!(rt.state.draft.text, "Before typed");
    assert!(prompts(&sent).is_empty());

    drop(_route);
    drop(_mic);
    let (_mic, events, stop) = mock_deferred_capture();
    let _route = mock_dictation_route(DictationRoute::Api);
    let (base, _hits) = spawn_transcribe_mock(1, "other conversation");
    let (mut rt, sent) = sending_runtime(&base, "Mine");
    tap(&mut rt);
    events.try_send(CaptureEvent::Started).expect("started");
    rt.frame(0.02);
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(stop.try_recv().ok(), Some(true));
    rt.update(|s, _| {
        let mut other = s.composer.picker.backend().cloned().expect("backend");
        other.session = "ses_2".into();
        s.composer.picker.bind(other);
    });
    rt.frame(0.02);
    let _ = events.try_send(CaptureEvent::Finished(Ok(sample_audio())));
    rt.frame(0.02);
    assert!(!rt.state.composer.voice.is_transcribing());
    assert!(prompts(&sent).is_empty());
}

#[test]
fn a_click_hands_the_keyboard_to_the_editor_and_a_keyboard_tap_keeps_the_button() {
    let (base, _hits) = spawn_transcribe_mock(1, "clicked");
    let _mic = mock_capture(true, Some(Ok(sample_audio())));
    let _route = mock_dictation_route(DictationRoute::Api);
    let (mut rt, sent) = sending_runtime(&base, "");
    rt.update(|_, tx| tx.focus("composer-voice", true));
    rt.frame(0.02);
    tap(&mut rt);
    press(&mut rt, Key::Enter, Mods::default());
    let mut got = Vec::new();
    wait_until(&mut rt, |_| {
        got.extend(prompts(&sent));
        !got.is_empty()
    });
    assert_eq!(got, ["clicked"]);

    drop(_route);
    drop(_mic);
    let (base, _hits) = spawn_transcribe_mock(1, "typed");
    let _mic = mock_capture(true, Some(Ok(sample_audio())));
    let _route = mock_dictation_route(DictationRoute::Api);
    let (mut rt, sent) = sending_runtime(&base, "");
    rt.update(|_, tx| tx.focus("composer-voice", true));
    rt.frame(0.02);
    let key_tap = |rt: &mut Runtime<State>, key: Key| {
        press(rt, key.clone(), Mods::default());
        rt.key_up(KeyEvent {
            key,
            mods: Mods::default(),
        });
        rt.frame(0.02);
    };
    key_tap(&mut rt, Key::Text(" ".into()));
    assert!(rt.state.composer.voice.is_recording());
    key_tap(&mut rt, Key::Enter);
    wait_until(&mut rt, |s| s.draft.text == "typed");
    assert!(prompts(&sent).is_empty());
}

#[test]
fn the_heard_words_stay_hands_free_and_leave_on_escape_or_send() {
    for end in [Key::Escape, Key::Enter] {
        let (base, _hits) = spawn_transcribe_mock(1, "final words");
        let (_mic, events, _stop) = mock_deferred_capture();
        let _route = mock_dictation_route(DictationRoute::Api);
        let (mut rt, sent) = sending_runtime(&base, "");
        tap(&mut rt);
        events.try_send(CaptureEvent::Started).expect("started");
        events
            .try_send(CaptureEvent::Partial("early words".into()))
            .expect("partial");
        rt.frame(0.02);
        assert!(rt.find("composer-dictation-heard").is_some());

        let sends = end == Key::Enter;
        press(&mut rt, end, Mods::default());
        if sends {
            events
                .try_send(CaptureEvent::Finished(Ok(sample_audio())))
                .expect("finished");
            let mut got = Vec::new();
            wait_until(&mut rt, |_| {
                got.extend(prompts(&sent));
                !got.is_empty()
            });
            assert_eq!(got, ["final words"]);
        }
        rt.frame(0.02);
        assert!(rt.find("composer-dictation-heard").is_none());
    }
}

#[test]
fn escape_cancels_the_dictation_and_leaves_the_session_running() {
    let _mic = mock_capture(true, Some(Ok(sample_audio())));
    let _route = mock_dictation_route(DictationRoute::Api);
    let (base, hits) = spawn_transcribe_mock(1, "never");
    let (mut rt, sent) = sending_runtime(&base, "keep");
    rt.update(|s, _| s.phase = Phase::Streaming);
    rt.frame(0.02);
    tap(&mut rt);
    press(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.composer.voice.is_recording());
    assert!(!rt.state.composer.voice.is_transcribing());
    assert!(rt.state.composer.escape_abort_at.is_none());
    assert_eq!(rt.state.draft.text, "keep");
    assert_eq!(hits.load(Ordering::SeqCst), 0);
    assert!(prompts(&sent).is_empty());
}

#[test]
fn touch_dictation_keeps_composer_unfocused_during_and_after_transcription() {
    let (base, hits) = spawn_transcribe_mock(1, "hands free touch");
    let _mic = mock_capture(true, Some(Ok(sample_audio())));
    let _route = mock_dictation_route(DictationRoute::Api);
    let (mut rt, _sent) = sending_runtime(&base, "");
    rt.set_touch_controls(true);
    rt.update(|s, _| s.shell.touch_override = true);
    rt.frame(0.02);
    rt.frame(0.02);
    assert!(rt.state.draft.focused);

    tap(&mut rt);
    assert!(rt.state.composer.voice.is_recording());
    assert!(!rt.state.draft.focused);

    tap(&mut rt);
    wait_until(&mut rt, |s| s.draft.text == "hands free touch");
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    assert!(!rt.state.draft.focused);

    click(&mut rt, "composer");
    assert!(rt.state.draft.focused);

    rt.update(|_, tx| rune_theme_codenomad::layout::clear_focus(tx));
    rt.frame(0.02);
    let (tx_reply, rx_reply) = bounded::<Result<String, &'static str>>(1);
    rt.update(|s, _| {
        let _ = fixture_transcribing(s, rx_reply);
        s.composer.shell_mode = true;
    });
    tx_reply.try_send(Ok("more words".into())).unwrap();
    rt.frame(0.02);
    rt.update(|s, _| s.composer.shell_mode = false);
    rt.frame(0.02);
    click(&mut rt, "composer-dictation-recovery-insert");
    assert_eq!(rt.state.draft.text, "hands free touch more words");
    assert!(!rt.state.draft.focused);

    let (tx_reply, rx_reply) = bounded::<Result<String, &'static str>>(1);
    rt.update(|s, _| {
        let _ = fixture_transcribing(s, rx_reply);
        s.composer.shell_mode = true;
    });
    tx_reply.try_send(Ok("drop me".into())).unwrap();
    rt.frame(0.02);
    click(&mut rt, "composer-dictation-recovery-discard");
    assert!(!rt.state.draft.focused);

    let (tx_reply, rx_reply) = bounded::<Result<String, &'static str>>(1);
    rt.update(|s, _| {
        let _ = fixture_transcribing(s, rx_reply);
    });
    tx_reply
        .try_send(Err("promptInput.voiceInput.error.transcribe"))
        .unwrap();
    rt.frame(0.02);
    rt.frame(0.02);
    click(&mut rt, "composer-voice-error-dismiss");
    assert!(!rt.state.draft.focused);
}
