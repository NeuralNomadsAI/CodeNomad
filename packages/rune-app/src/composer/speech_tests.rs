use super::speech::*;
use crate::{Phase, State, init, strings::t};
use codenomad_client::bounded;
use rune::{Env, Runtime};
use serde_json::json;
use std::rc::Rc;

fn find_node<'a>(node: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
    if node["key"].as_str() == Some(key) {
        return Some(node);
    }
    node["children"]
        .as_array()?
        .iter()
        .find_map(|child| find_node(child, key))
}

fn has_state(node: &serde_json::Value, state: &str) -> bool {
    node["states"]
        .as_array()
        .is_some_and(|states| states.iter().any(|entry| entry.as_str() == Some(state)))
}

fn click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing key: {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
}

fn dictation_runtime() -> Runtime<State> {
    let mut state = init();
    state.show_chat();
    state.phase = Phase::Ready;
    state.composer.voice.mode = Mode::Dictation;
    crate::settings::fixture_settings(&mut state, json!({ "showPromptVoiceInput": true }));
    let mut rt = Runtime::new(state, crate::view, (1000.0, 720.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(0.02);
    rt
}

#[test]
fn dictation_transcription_while_composer_blocked_retains_recovery_banner_and_inserts_when_unblocked()
 {
    let mut rt = dictation_runtime();
    let (tx_reply, rx_reply) = bounded::<Result<String, &'static str>>(1);
    let mut cancelled = None;
    rt.update(|s, _| {
        s.draft = rune::edit::TextEdit::new("Existing");
        let scope = Rc::downgrade(&s.input_scope);
        cancelled = Some(s.composer.voice.fixture_transcribing(scope, rx_reply));
        // Composer becomes blocked while transcription is in flight.
        s.composer.shell_mode = true;
    });
    let cancelled = cancelled.expect("cancelled receiver");
    rt.frame(0.02);
    assert!(
        !cancelled.is_closed(),
        "in-flight transcription in the same session must stay alive while composer is temporarily blocked"
    );

    // Transcription completes while composer cannot accept insertion.
    tx_reply
        .try_send(Ok("recovered dictation words".into()))
        .expect("send transcript");
    rt.frame(0.02);

    assert_eq!(rt.state.draft.text, "Existing");
    assert_eq!(
        recovered_transcript(&rt.state),
        Some("recovered dictation words")
    );
    assert_eq!(
        unavailable_reason_key(&rt.state),
        "voice.command.pendingTranscription"
    );

    let tree = rt.accessibility_json();
    let tree_text = tree.to_string();
    assert!(tree_text.contains(t("promptInput.voiceInput.recovery.saved")));
    assert!(tree_text.contains("recovered dictation words"));
    let insert_btn = find_node(&tree, "composer-dictation-recovery-insert").expect("insert button");
    assert!(
        has_state(insert_btn, "disabled"),
        "insert button must be disabled while composer cannot accept insertion"
    );
    assert_eq!(
        insert_btn["description"].as_str(),
        Some(t("voice.command.composerUnavailable"))
    );
    let discard_btn =
        find_node(&tree, "composer-dictation-recovery-discard").expect("discard button");
    assert!(!has_state(discard_btn, "disabled"));

    // Unblock composer -> insert button becomes enabled and inserts the recovered text.
    rt.update(|s, _| {
        s.composer.shell_mode = false;
    });
    rt.frame(0.02);
    let tree = rt.accessibility_json();
    let insert_btn = find_node(&tree, "composer-dictation-recovery-insert").expect("insert button");
    assert!(!has_state(insert_btn, "disabled"));

    click(&mut rt, "composer-dictation-recovery-insert");
    assert_eq!(rt.state.draft.text, "Existing recovered dictation words");
    assert_eq!(recovered_transcript(&rt.state), None);
    assert!(rt.find("composer-dictation-recovery").is_none());
}

#[test]
fn dictation_recovery_banner_discard_clears_buffer_without_modifying_draft() {
    let mut rt = dictation_runtime();
    let (tx_reply, rx_reply) = bounded::<Result<String, &'static str>>(1);
    rt.update(|s, _| {
        s.draft = rune::edit::TextEdit::new("Keep me");
        let scope = Rc::downgrade(&s.input_scope);
        let _ = s.composer.voice.fixture_transcribing(scope, rx_reply);
        s.composer.shell_mode = true;
    });
    tx_reply
        .try_send(Ok("discardable words".into()))
        .expect("send transcript");
    rt.frame(0.02);
    assert_eq!(recovered_transcript(&rt.state), Some("discardable words"));

    click(&mut rt, "composer-dictation-recovery-discard");
    assert_eq!(recovered_transcript(&rt.state), None);
    assert!(rt.find("composer-dictation-recovery").is_none());
    assert_eq!(rt.state.draft.text, "Keep me");
}

#[test]
fn dictation_recovery_buffer_retains_when_draft_changes_and_clears_on_scope_change() {
    let mut rt = dictation_runtime();
    let (tx_reply, rx_reply) = bounded::<Result<String, &'static str>>(1);
    rt.update(|s, _| {
        s.draft = rune::edit::TextEdit::new("Initial");
        let scope = Rc::downgrade(&s.input_scope);
        let text = s.draft.text.clone();
        let range = s.draft.range();
        let _ = s
            .composer
            .voice
            .fixture_transcribing_with_snapshot(scope, text, range, rx_reply);
        // User edits draft before transcription completes.
        s.draft = rune::edit::TextEdit::new("User edited draft");
    });
    tx_reply
        .try_send(Ok("spoken while editing".into()))
        .expect("send transcript");
    rt.frame(0.02);

    assert_eq!(rt.state.draft.text, "User edited draft");
    assert_eq!(
        recovered_transcript(&rt.state),
        Some("spoken while editing")
    );
    assert!(rt.find("composer-dictation-recovery").is_some());

    // Renewing session scope clears the recovery buffer so it never leaks to another session.
    rt.update(|s, _| {
        s.renew_scope();
    });
    rt.frame(0.02);
    assert_eq!(recovered_transcript(&rt.state), None);
    assert!(rt.find("composer-dictation-recovery").is_none());
}
