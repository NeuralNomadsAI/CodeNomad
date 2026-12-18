use super::*;
use crate::composer::draft::Attachment;

#[test]
fn rejected_typed_command_waits_for_its_custom_homonym_before_retry() {
    use crate::transport::{Command, PromptOutcome};

    let mut rt = runtime();
    let (sender, receiver) = bounded(1);
    rt.state.commands = Some(sender);
    rt.state.composer.picker.add_test_command("compact");
    rt.state.draft = TextEdit::new("/compact ");
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let Command::Slash { attempt, name, .. } = receiver.try_recv().unwrap() else {
        panic!("expected custom command");
    };
    assert_eq!(name, "compact");
    crate::composer::acknowledge(&mut rt.state, &attempt, PromptOutcome::Rejected);
    assert_eq!(rt.state.draft.text, "/compact ");

    rt.state.composer.picker.commands.items.clear();
    assert!(rt.state.composer.picker.command_unavailable("/compact "));
    assert_eq!(
        rt.state.composer.picker.selected_command("/compact "),
        Some(("compact", ""))
    );
    assert!(!crate::composer::can_send(&rt.state));
    rt.state.composer.picker.add_test_command("compact");
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    assert!(matches!(
        receiver.try_recv(),
        Ok(Command::Slash { name, text, .. }) if name == "compact" && text.is_empty()
    ));
}

#[test]
fn pasted_known_command_uses_current_catalogue_without_requiring_picker_selection() {
    let mut rt = runtime();
    let (sender, receiver) = bounded(1);
    rt.state.commands = Some(sender);
    rt.state
        .composer
        .picker
        .commands
        .items
        .push(Item::Command(named("review")));
    rt.paste("/review @docs 🦀");
    rt.frame(0.0);
    assert!(!rt.state.composer.picker.open());
    assert!(
        rt.state
            .composer
            .draft
            .attach(Attachment::Path("./docs".into()))
    );
    press(&mut rt, Key::Enter, Mods::default());
    let crate::transport::Command::Slash {
        attempt,
        name,
        text,
        ..
    } = receiver.try_recv().unwrap()
    else {
        panic!("expected native command")
    };
    assert_eq!((name.as_str(), text.as_str()), ("review", "./docs 🦀"));
    crate::composer::acknowledge(
        &mut rt.state,
        &attempt,
        crate::transport::PromptOutcome::Unconfirmed,
    );
    assert_eq!(rt.state.draft.text, "/review @docs 🦀");
    press(&mut rt, Key::Enter, Mods::default());
    assert!(receiver.try_recv().is_err());
    rt.state.draft = TextEdit::new("/review  ./docs 🦀");
    assert!(!crate::composer::can_send(&rt.state));
    rt.state.draft = TextEdit::new("a different prompt");
    assert!(crate::composer::can_send(&rt.state));
    rt.update(|s, tx| assert!(crate::composer::recall::step(s, true, true, tx)));
    assert_eq!(rt.state.draft.text, "/review ./docs 🦀");
    assert!(!crate::composer::can_send(&rt.state));
}

#[test]
fn rejected_b_does_not_release_recalled_a_with_a_lost_receipt() {
    use crate::transport::{Command, PromptOutcome};
    let mut rt = runtime();
    let (sender, receiver) = bounded(1);
    rt.state.commands = Some(sender);
    for name in ["a", "b"] {
        rt.state
            .composer
            .picker
            .commands
            .items
            .push(Item::Command(named(name)));
    }
    let submit = |rt: &mut Runtime<State>, text: &str| {
        rt.update(|s, tx| {
            s.draft.replace_text(text);
            tx.focus("composer", false);
        });
        rt.frame(0.0);
        press(rt, Key::Enter, Mods::default());
        let Command::Slash { attempt, .. } = receiver.try_recv().unwrap() else {
            panic!("expected slash")
        };
        attempt
    };
    let a = submit(&mut rt, "/a one");
    crate::composer::acknowledge(&mut rt.state, &a, PromptOutcome::Unconfirmed);
    let b = submit(&mut rt, "/b two");
    crate::composer::acknowledge(&mut rt.state, &b, PromptOutcome::Rejected);
    rt.update(|s, tx| {
        assert!(crate::composer::recall::step(s, true, true, tx));
        assert_eq!(s.draft.text.trim(), "/b two");
        assert!(crate::composer::recall::step(s, true, true, tx));
    });
    assert_eq!(rt.state.draft.text.trim(), "/a one");
    assert!(crate::composer::actions::command_held(&rt.state));
    press(&mut rt, Key::Enter, Mods::default());
    assert!(receiver.try_recv().is_err());
    crate::composer::acknowledge(&mut rt.state, &b, PromptOutcome::Confirmed(b.clone()));
    assert!(crate::composer::actions::command_held(&rt.state));
    crate::composer::acknowledge(&mut rt.state, &a, PromptOutcome::Confirmed(a.clone()));
    assert!(!crate::composer::actions::command_held(&rt.state));
}

#[test]
fn final_input_recalling_custom_compact_preserves_the_selected_builtin_draft() {
    recall_custom_over_builtin("compact");
}

#[test]
fn final_input_recalling_custom_undo_preserves_the_selected_builtin_draft() {
    recall_custom_over_builtin("undo");
}

fn recall_custom_over_builtin(command: &str) {
    use crate::composer::{acknowledge, can_send, recall};
    use crate::transport::{Command, PromptOutcome};

    let mut rt = runtime();
    let (sender, receiver) = bounded(1);
    rt.state.commands = Some(sender);
    rt.state.phase = Phase::Streaming;
    rt.state.composer.picker.add_test_command(command);
    let send_custom = |rt: &mut Runtime<State>, stage: &str| {
        press(rt, Key::Enter, Mods::default());
        let Ok(Command::Slash {
            attempt,
            name,
            text,
            ..
        }) = receiver.try_recv()
        else {
            panic!("{stage}: expected custom /{command}");
        };
        assert_eq!((name.as_str(), text.as_str()), (command, ""));
        acknowledge(
            &mut rt.state,
            &attempt,
            PromptOutcome::Confirmed(attempt.clone()),
        );
    };

    let draft = format!("/{command} ");
    rt.paste(&draft);
    rt.frame(0.0);
    send_custom(&mut rt, "initial send");
    rt.update(|_, tx| tx.focus("composer", false));
    rt.frame(0.0);
    rt.paste(draft.trim_end());
    rt.frame(0.0);
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.draft.text, draft);
    assert!(!can_send(&rt.state), "built-in /{command} waits for idle");

    let skill = Attachment::Skill {
        id: "review".into(),
        name: "Review".into(),
    };
    rt.update(|s, tx| {
        assert!(s.composer.draft.attach(skill.clone()));
        assert!(recall::step(s, true, true, tx));
    });
    rt.frame(0.0);
    assert_eq!(rt.state.draft.text, draft);
    assert!(rt.state.composer.draft.attachments.is_empty());
    send_custom(&mut rt, "recall");

    assert!(rt.state.composer.recall.is_none());
    assert_eq!(rt.state.draft.text, draft);
    assert_eq!(rt.state.composer.draft.attachments, [skill]);
    assert!(
        !can_send(&rt.state),
        "restored /{command} must remain built-in"
    );
}

#[test]
fn recalling_a_builtin_does_not_inherit_the_custom_draft_route() {
    use crate::composer::{can_send, recall};

    let mut rt = runtime();
    let (sender, _receiver) = bounded(1);
    rt.state.commands = Some(sender);
    rt.state.phase = Phase::Streaming;
    assert!(recall::record(&mut rt.state, "/redo".into(), true));
    rt.state.composer.picker.add_test_command("redo");
    rt.paste("/redo ");
    rt.frame(0.0);
    assert!(can_send(&rt.state));
    rt.update(|s, tx| {
        assert!(recall::step(s, true, true, tx));
        assert_eq!(s.draft.text, "/redo");
        assert!(!can_send(s), "recalled built-in waits for idle");
        assert!(recall::step(s, false, true, tx));
        assert_eq!(s.draft.text, "/redo ");
        assert!(can_send(s), "restored custom command can run");
        s.composer.picker.commands.items.clear();
        assert!(s.composer.picker.command_unavailable(&s.draft.text));
    });
}
