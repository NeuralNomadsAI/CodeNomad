use super::*;
use crate::transport::{Command, PromptOutcome};
use rune::{Env, Key, Runtime};

#[test]
fn a_cross_session_command_recall_keeps_the_name_and_compacts_its_arguments() {
    let mut s = crate::init();
    let long = "x".repeat(40 * 1024);
    s.prompt_history
        .fixture_push("other-tab", "other-session", format!("/inspect {long}"));
    s.prompt_history.entries.front_mut().unwrap().kind = InputKind::Slash(CommandOrigin::Custom);
    assert!(step(&mut s, true, true, &mut Tx::default()));
    assert_eq!(s.draft.text, "/inspect [pasted #1]");
    let args = s.draft.text.strip_prefix("/inspect ").unwrap();
    assert_eq!(
        s.composer.draft.resolve_args(&s.draft, args).as_deref(),
        Some(long.as_str())
    );
}

#[test]
fn a_slash_like_ordinary_prompt_stays_a_prompt_on_cross_session_recall() {
    let mut s = crate::init();
    let long = format!("/btw {}", "x".repeat(40 * 1024));
    s.prompt_history
        .fixture_push("other-tab", "other-session", long.clone());
    assert!(step(&mut s, true, true, &mut Tx::default()));
    assert_eq!(s.draft.text, "[pasted #1]");
    assert_eq!(s.composer.draft.resolve_text(&s.draft.text), Some(long));
}

#[test]
fn a_refused_attempt_is_recallable_without_overwriting_new_edits() {
    let (out, commands) = codenomad_client::bounded(1);
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    s.commands = Some(out);
    s.draft = TextEdit::new("attempt");
    s.composer.picker.set_attachments_supported(true);
    let file = Attachment::Device {
        name: "device.txt".into(),
        mime: "text/plain".into(),
        bytes: std::sync::Arc::from(b"here".as_slice()),
        token: None,
    };
    assert!(s.composer.draft.attach(file.clone()));
    let mut rt = Runtime::new(s, crate::view, (900.0, 600.0), Env::new(false, 1.0));
    rt.update(|s, tx| {
        tx.focus("composer", false);
        crate::composer::send(s, tx, false);
    });
    let Command::Prompt(first) = commands.try_recv().unwrap() else {
        panic!("first prompt")
    };
    assert!(rt.state.composer.pending());
    rt.frame(0.0);
    rt.update(|_, tx| tx.focus("composer", false));
    rt.frame(0.0);
    rt.paste("next draft");
    rt.frame(0.0);
    assert_eq!(rt.state.draft.text, "next draft");
    rt.key(Key::Enter.into());
    rt.frame(0.0);
    assert!(commands.try_recv().is_err());
    rt.update(|s, _| crate::composer::acknowledge(s, &first.id.unwrap(), PromptOutcome::Rejected));
    assert_eq!(rt.state.draft.text, "next draft");
    assert!(rt.state.messages.is_empty());

    rt.update(|s, tx| assert!(step(s, true, true, tx)));
    assert_eq!(rt.state.draft.text, "attempt");
    assert_eq!(rt.state.composer.draft.attachments, [file]);
    rt.paste(" edited");
    rt.frame(0.0);
    assert_eq!(fresh(&rt.state).0.text, "next draft");
    rt.key(Key::Down.into());
    rt.frame(0.0);
    assert_eq!(rt.state.draft.text, "next draft");
    assert!(rt.state.composer.draft.attachments.is_empty());
    rt.update(|s, tx| assert!(step(s, true, true, tx)));
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let Command::Prompt(recalled) = commands.try_recv().unwrap() else {
        panic!("recalled prompt")
    };
    assert_eq!(recalled.text, "attempt");
    assert_eq!(recalled.files.len(), 1);
    assert_eq!(rt.state.draft.text, "next draft");
}

#[test]
fn draft_review_removed_paste_does_not_block_keyboard_history() {
    let mut s = crate::init();
    let mut tx = Tx::default();
    s.prompt_history.fixture_push("", "", "previous".into());
    assert!(crate::composer::long_paste::paste(
        &mut s,
        "a\nb\nc\nd",
        &mut tx
    ));
    s.composer.draft.remove(&mut s.draft, 0);
    assert!(s.draft.text.is_empty());
    assert!(step(&mut s, true, false, &mut tx));
    assert_eq!(s.draft.text, "previous");
    assert!(step(&mut s, false, false, &mut tx));
    s.draft.undo();
    assert_eq!(
        s.composer.draft.resolve_text(&s.draft.text).as_deref(),
        Some("a\nb\nc\nd")
    );
}

#[test]
fn draft_review_short_cross_session_paste_stays_an_ordinary_prompt() {
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    let (out, commands) = codenomad_client::bounded(1);
    s.commands = Some(out);
    let text = "/btw one\ntwo\nthree\nfour";
    s.prompt_history.fixture_push("other", "other", text.into());
    let mut tx = Tx::default();
    assert!(step(&mut s, true, true, &mut tx));
    crate::composer::send(&mut s, &mut tx, false);
    assert!(matches!(commands.try_recv(), Ok(Command::Prompt(prompt)) if prompt.text == text));
}

#[test]
fn recall_conversation_aba_invalidates_stale_recall_without_overwriting_draft() {
    let mut s = crate::init();
    let mut tx = Tx::default();
    let mut b1 = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    b1.workspace = "ws".into();
    b1.session = "ses_1".into();
    let mut b2 = b1.clone();
    b2.session = "ses_2".into();

    s.composer.picker.bind(b1.clone());
    s.draft = TextEdit::new("draft A");
    assert!(record(&mut s, "old A".into(), false));
    assert!(step(&mut s, true, true, &mut tx));
    assert_eq!(s.draft.text, "old A");
    assert!(can_browse(&s, false));

    // Conversation A -> B -> A rotates binding_scope; stale recall must never restore "draft A".
    s.composer.picker.bind(b2);
    s.composer.picker.bind(b1);
    s.draft = TextEdit::new("fresh after return");
    assert!(!can_browse(&s, false));
    assert_eq!(fresh(&s).0.text, "fresh after return");
    restore(&mut s);
    assert_eq!(s.draft.text, "fresh after return");
    assert!(s.composer.recall.is_none());
}

#[test]
fn recall_step_and_restore_advance_draft_epoch_and_accept_identical_entries() {
    let mut s = crate::init();
    let mut tx = Tx::default();
    s.prompt_history.fixture_push("", "", "same".into());
    s.prompt_history.fixture_push("", "", "same".into());
    s.draft = TextEdit::new("same");
    s.draft.set_caret(4);
    let epoch_before = s.composer.sync_draft_epoch(&s.draft);

    // Stepping across two identical entries and back to an identical fresh draft works cleanly.
    assert!(step(&mut s, true, true, &mut tx));
    let first_id = s.composer.recall.as_ref().unwrap().id();
    assert!(step(&mut s, true, true, &mut tx));
    let second_id = s.composer.recall.as_ref().unwrap().id();
    assert!(second_id < first_id);
    assert_eq!(s.draft.text, "same");

    assert!(step(&mut s, false, true, &mut tx));
    assert_eq!(s.composer.recall.as_ref().unwrap().id(), first_id);
    assert!(step(&mut s, false, true, &mut tx));
    assert!(s.composer.recall.is_none());
    assert_eq!(s.draft.text, "same");
    assert_eq!(s.draft.range(), (4, 4));
    assert_ne!(s.composer.sync_draft_epoch(&s.draft), epoch_before);
}
