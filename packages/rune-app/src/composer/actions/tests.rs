use super::*;
use crate::{
    Phase,
    composer::draft::Attachment,
    transport::{Command, PromptOutcome},
};
use codenomad_client::prompt::Delivery;
use rune::{Env, Runtime, Tx, edit::TextEdit};

#[test]
fn alternate_inverts_the_confirmed_follow_up_only_while_running() {
    for (preferred, alternate, expected) in [
        (false, false, Delivery::Steer),
        (false, true, Delivery::Queue),
        (true, false, Delivery::Queue),
        (true, true, Delivery::Steer),
    ] {
        assert_eq!(follow_up_delivery(true, preferred, alternate), expected);
        assert_eq!(
            follow_up_delivery(false, preferred, alternate),
            Delivery::Steer
        );
    }
}

#[test]
fn sends_attachment_only_and_sets_the_confirmed_identity() {
    let (sender, receiver) = codenomad_client::bounded(1);
    let mut s = crate::init();
    s.phase = Phase::Ready;
    s.composer.picker.set_attachments_supported(true);
    s.commands = Some(sender);
    s.composer.draft.attach(Attachment::Skill {
        id: "review".into(),
        name: "Review".into(),
    });
    let mut rt = Runtime::new(s, crate::view, (600.0, 600.0), Env::new(false, 1.0));
    rt.update(|s, tx| send(s, tx, false));
    let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
        panic!("expected prompt")
    };
    assert_eq!(prompt.text, "");
    assert_eq!(prompt.skills[0].id, "review");
    assert!(rt.state.composer.draft.attachments.is_empty());
    let id = prompt.id.unwrap();
    assert_eq!(rt.state.messages[0].id, id);
    acknowledge(
        &mut rt.state,
        "foreign",
        PromptOutcome::Confirmed("other".into()),
    );
    assert_eq!(rt.state.messages[0].id, id);
    acknowledge(
        &mut rt.state,
        &id,
        PromptOutcome::Confirmed("confirmed".into()),
    );
    assert_eq!(rt.state.messages[0].id, "confirmed");
    assert!(
        matches!(&rt.state.messages[0].parts[0], crate::content::Part::Skill(skill) if skill.id == "confirmed-skill-0")
    );
}

#[test]
fn streaming_follow_up_survives_backpressure_and_sends_the_paste_once() {
    let pasted = "one\r\ntwo\r\nthree\r\nfour 🦀";
    for alternate in [false, true] {
        let (sender, receiver) = codenomad_client::bounded(1);
        let mut s = crate::init();
        s.phase = Phase::Streaming;
        sender.try_send(Command::SyncInbox(1)).unwrap();
        s.commands = Some(sender);
        let mut rt = Runtime::new(s, crate::view, (600.0, 600.0), Env::new(false, 1.0));
        rt.update(|s, tx| {
            assert!(super::super::long_paste::paste(s, pasted, tx));
            assert_eq!(s.draft.text, "[pasted #1]");
            assert!(can_send(s));
            send(s, tx, alternate);
        });
        for now in [0.1, 60.0, 180.0] {
            rt.frame(now);
            rt.update(|s, tx| {
                assert!(!poll_queued_input(s, tx));
                send(s, tx, alternate);
            });
            assert!(rt.state.composer.pending());
            assert!(!rt.state.composer.send_error);
            assert!(rt.state.composer.pending_prompt_id().is_none());
        }
        assert!(matches!(receiver.try_recv(), Ok(Command::SyncInbox(1))));
        rt.update(|s, tx| assert!(poll_queued_input(s, tx)));
        let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
            panic!("expected prompt");
        };
        assert_eq!(prompt.text, pasted.replace("\r\n", "\n"));
        assert!(prompt.files.is_empty());
        assert_eq!(
            prompt.delivery,
            Some(follow_up_delivery(true, false, alternate))
        );
        let id = prompt.id.unwrap();
        assert_eq!(rt.state.composer.pending_prompt_id(), Some(id.as_str()));
        acknowledge(&mut rt.state, &id, PromptOutcome::Confirmed(id.clone()));
        rt.update(|s, tx| assert!(!poll_queued_input(s, tx)));
        assert!(receiver.is_empty());
        assert!(rt.state.draft.text.is_empty());
        assert!(matches!(rt.state.phase, Phase::Streaming));
    }
}

#[test]
fn a_replaced_command_pipe_restores_the_unsubmitted_draft_without_a_receipt_hold() {
    let (sender, old) = codenomad_client::bounded(1);
    sender.try_send(Command::SyncInbox(1)).unwrap();
    let mut s = crate::init();
    s.phase = Phase::Streaming;
    s.commands = Some(sender);
    s.draft = TextEdit::new("keep this");
    let mut rt = Runtime::new(s, crate::view, (600.0, 600.0), Env::new(false, 1.0));
    rt.update(|s, tx| send(s, tx, false));
    let (sender, new) = codenomad_client::bounded(1);
    rt.update(|s, tx| {
        s.commands = Some(sender);
        assert!(poll_queued_input(s, tx));
    });
    assert!(matches!(old.try_recv(), Ok(Command::SyncInbox(1))));
    assert!(old.is_empty() && new.is_empty());
    assert!(rt.state.composer.unconfirmed_id().is_none());
    assert!(rt.state.composer.send_error);
    assert_eq!(rt.state.draft.text, "keep this");
    rt.update(super::super::view::changed);
    assert!(!rt.state.composer.send_error);
}

#[test]
fn admission_expired_input_cannot_dispatch_when_the_pipe_reopens() {
    let (sender, receiver) = codenomad_client::bounded(1);
    sender.try_send(Command::SyncInbox(1)).unwrap();
    let mut s = crate::init();
    s.phase = Phase::Ready;
    s.commands = Some(sender);
    s.draft = TextEdit::new("delayed");
    let mut tx = Tx::default();
    send(&mut s, &mut tx, false);
    assert!(s.composer.input_waiting());
    s.composer.expire_queued_input_for_test();
    assert!(matches!(receiver.try_recv(), Ok(Command::SyncInbox(1))));

    assert!(poll_queued_input(&mut s, &mut tx));
    assert!(receiver.is_empty(), "expired prompt reached the transport");
    assert_eq!(s.draft.text, "delayed");
    assert!(s.composer.send_error);
    assert!(!s.composer.pending());
    assert!(s.messages.is_empty());
}

#[test]
fn admission_rejected_prompt_preserves_newer_running_activity() {
    use crate::transport::Event;
    let (sender, receiver) = codenomad_client::bounded(1);
    let (events, incoming) = codenomad_client::bounded(2);
    let mut s = crate::init();
    s.phase = Phase::Ready;
    s.commands = Some(sender);
    s.incoming = Some(incoming);
    s.draft = TextEdit::new("refused");
    send(&mut s, &mut Tx::default(), false);
    let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
        panic!("expected prompt");
    };
    events
        .try_send(Event::ObservedRunning {
            running: true,
            version: 1,
        })
        .unwrap();
    events
        .try_send(Event::PromptAcknowledged {
            attempted: prompt.id.unwrap(),
            outcome: PromptOutcome::Rejected,
        })
        .unwrap();
    crate::chat::events::poll_chat(&mut s, 8);

    assert_eq!(s.draft.text, "refused");
    assert!(s.messages.is_empty());
    assert!(matches!(s.phase, Phase::Streaming));
}

#[test]
fn cancelling_a_waiting_send_restores_the_draft_without_a_failure_notice() {
    let (sender, receiver) = codenomad_client::bounded(1);
    sender.try_send(Command::SyncInbox(1)).unwrap();
    let mut s = crate::init();
    s.phase = Phase::Streaming;
    s.commands = Some(sender);
    s.draft = TextEdit::new("one follow-up");
    let mut tx = Tx::default();
    send(&mut s, &mut tx, false);
    assert!(s.composer.input_waiting());
    cancel_queued_input(&mut s);
    assert_eq!(s.draft.text, "one follow-up");
    assert!(!s.composer.pending());
    assert!(!s.composer.send_error);
    assert!(matches!(receiver.try_recv(), Ok(Command::SyncInbox(1))));
    assert!(!poll_queued_input(&mut s, &mut tx));
    assert!(receiver.is_empty());
}

#[test]
fn send_controls_do_not_report_a_failure_when_the_device_is_still_reading() {
    let (sender, receiver) = codenomad_client::bounded(1);
    let mut s = crate::init();
    s.phase = Phase::Streaming;
    s.commands = Some(sender);
    s.draft = TextEdit::new("keep this");
    let mut rt = Runtime::new(s, crate::view, (600.0, 600.0), Env::new(false, 1.0));
    rt.update(|s, tx| {
        assert!(can_send(s));
        s.composer.device.choosing = true;
        send_button(s, tx);
        send(s, tx, false);
    });
    assert!(receiver.is_empty());
    assert!(!rt.state.composer.send_error);
    assert_eq!(rt.state.draft.text, "keep this");
}

#[test]
fn queue_has_no_echo_and_a_failed_send_preserves_newer_text() {
    let (sender, receiver) = codenomad_client::bounded(1);
    let mut s = crate::init();
    s.phase = Phase::Streaming;
    s.commands = Some(sender);
    s.draft = TextEdit::new("Original");
    let mut rt = Runtime::new(s, crate::view, (600.0, 600.0), Env::new(false, 1.0));
    rt.update(|s, tx| send(s, tx, true));
    let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
        panic!("expected prompt")
    };
    assert_eq!(prompt.delivery, Some(Delivery::Queue));
    assert_eq!(prompt.resume, Some(false));
    assert!(rt.state.messages.is_empty());
    rt.state.draft = TextEdit::new("Newer");
    let id = prompt.id.unwrap();
    acknowledge(&mut rt.state, &id, PromptOutcome::Rejected);
    assert_eq!(rt.state.draft.text, "Newer");
    assert!(rt.state.composer.send_error);

    rt.update(|s, tx| send(s, tx, false));
    let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
        panic!("expected prompt")
    };
    assert_eq!(prompt.delivery, Some(Delivery::Steer));
    assert_eq!(rt.state.messages.len(), 1);
    acknowledge(&mut rt.state, &prompt.id.unwrap(), PromptOutcome::Rejected);
    assert_eq!(rt.state.draft.text, "Newer");
    assert!(rt.state.messages.is_empty());
}

#[test]
fn confirmed_prompt_ignores_late_rejection() {
    for (queued, page_changed) in [(false, false), (false, true), (true, false)] {
        let (sender, receiver) = codenomad_client::bounded(1);
        let (out, incoming) = codenomad_client::bounded(2);
        let mut s = crate::init();
        s.phase = if queued {
            Phase::Streaming
        } else {
            Phase::Ready
        };
        s.commands = Some(sender);
        s.incoming = Some(incoming);
        s.draft = TextEdit::new("already sent");
        let mut rt = Runtime::new(s, crate::view, (600.0, 600.0), Env::new(false, 1.0));
        rt.update(|s, tx| send(s, tx, queued));
        let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
            panic!("expected prompt")
        };
        let id = prompt.id.unwrap();
        let confirmation = if queued {
            crate::transport::Event::InboxDelta(codenomad_client::inbox::InboxDelta::Removed(
                id.clone(),
            ))
        } else {
            crate::transport::Event::Message(rt.state.messages[0].as_ref().clone())
        };
        out.try_send(confirmation).unwrap();
        crate::chat::events::poll_chat(&mut rt.state, 64);
        if page_changed {
            out.try_send(crate::transport::Event::History(vec![]))
                .unwrap();
            crate::chat::events::poll_chat(&mut rt.state, 64);
        }
        out.try_send(crate::transport::Event::PromptAcknowledged {
            attempted: id.clone(),
            outcome: PromptOutcome::Rejected,
        })
        .unwrap();
        crate::chat::events::poll_chat(&mut rt.state, 64);
        assert!(!rt.state.composer.send_error);
        assert!(!rt.state.composer.pending());
        assert!(rt.state.composer.unconfirmed_id().is_none());
        assert!(rt.state.draft.text.is_empty());
        assert_eq!(
            rt.state.messages.iter().any(|row| row.id == id),
            !queued && !page_changed
        );
    }
}

#[test]
fn repeated_send_during_reconciliation_keeps_the_uncertain_notice() {
    let (sender, receiver) = codenomad_client::bounded(1);
    let mut s = crate::init();
    s.phase = Phase::Ready;
    s.commands = Some(sender);
    s.draft = TextEdit::new("hello");
    let mut rt = Runtime::new(s, crate::view, (600.0, 600.0), Env::new(false, 1.0));
    rt.update(|s, tx| send(s, tx, false));
    let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
        panic!("expected prompt")
    };
    let id = prompt.id.unwrap();
    acknowledge(&mut rt.state, &id, PromptOutcome::Unconfirmed);
    rt.update(|s, tx| send(s, tx, false));
    assert!(receiver.is_empty());
    assert_eq!(rt.state.composer.unconfirmed_id(), Some(id.as_str()));
    assert!(!rt.state.composer.send_error);
    assert_eq!(rt.state.draft.text, "hello");
}

#[test]
fn reader_proof_beats_a_rejection_on_the_receipt_lane() {
    for outcome in [
        PromptOutcome::Rejected,
        PromptOutcome::Confirmed("different".into()),
    ] {
        let (sender, commands) = codenomad_client::bounded(1);
        let (out, incoming) = codenomad_client::bounded(1);
        let (mut s, (reader, lane)) = (crate::init(), crate::chat::reader::Reader::open());
        s.phase = Phase::Ready;
        s.commands = Some(sender);
        s.incoming = Some(incoming);
        let generation = reader.generation();
        s.reader = Some(reader);
        s.draft = TextEdit::new("already accepted");
        let mut rt = Runtime::new(s, crate::view, (600.0, 600.0), Env::new(false, 1.0));
        rt.update(|s, tx| send(s, tx, false));
        let Command::Prompt(prompt) = commands.try_recv().unwrap() else {
            panic!("expected prompt");
        };
        let id = prompt.id.unwrap();
        out.try_send(crate::transport::Event::PromptAcknowledged {
            attempted: id.clone(),
            outcome,
        })
        .unwrap();
        lane.events
            .try_send((
                generation,
                0,
                crate::transport::Event::Message(rt.state.messages[0].as_ref().clone()),
            ))
            .unwrap();
        crate::chat::events::poll_chat(&mut rt.state, 64);
        assert!(rt.state.draft.text.is_empty());
        assert!(!rt.state.composer.send_error);
        assert!(rt.state.messages.iter().any(|row| row.id == id));
        assert!(!rt.state.messages.iter().any(|row| row.id == "different"));
    }
}

#[test]
fn editing_recalled_text_does_not_detach_the_uncertain_fresh_draft() {
    let (sender, receiver) = codenomad_client::bounded(1);
    let mut s = crate::init();
    s.phase = Phase::Ready;
    s.commands = Some(sender);
    s.draft = TextEdit::new("sent prompt");
    let mut rt = Runtime::new(s, crate::view, (600.0, 600.0), Env::new(false, 1.0));
    rt.update(|s, tx| send(s, tx, false));
    let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
        panic!("expected prompt");
    };
    let id = prompt.id.unwrap();
    acknowledge(&mut rt.state, &id, PromptOutcome::Unconfirmed);
    rt.update(|s, tx| {
        assert!(super::super::recall::step(s, true, true, tx));
        s.draft.replace_text("edited recall");
        s.composer.mark_edited();
        confirm_unconfirmed_id(s, &id);
        assert_eq!(s.draft.text, "edited recall");
        super::super::recall::restore(s);
    });
    assert!(rt.state.draft.text.is_empty());
    assert!(rt.state.composer.unconfirmed_id().is_none());
}

#[test]
fn admission_voice_waits_for_the_same_history_confirmation_as_typed_input() {
    let (sender, receiver) = codenomad_client::bounded(1);
    let mut s = crate::init();
    s.phase = Phase::Ready;
    s.commands = Some(sender);
    s.draft = TextEdit::new("typed draft");
    s.transcript_display
        .messages
        .fixture_turn_confirmation(&s.input_scope);
    assert!(!can_send(&s));
    assert!(send_voice_prompt(&mut s, "via voice").is_err());
    assert!(receiver.is_empty());
    assert_eq!(s.draft.text, "typed draft");
    s.renew_scope();
    assert!(send_voice_prompt(&mut s, "via voice").is_ok());
}

#[test]
fn admission_voice_waits_for_reader_settlement() {
    let (sender, receiver) = codenomad_client::bounded(1);
    let mut s = crate::init();
    s.phase = Phase::Streaming;
    s.commands = Some(sender);
    let (mut reader, _lane) = crate::chat::reader::Reader::open();
    reader.observed_running(false, 1, true);
    assert!(reader.is_settling());
    s.reader = Some(reader);
    assert!(send_voice_prompt(&mut s, "via voice").is_err());
    assert!(receiver.is_empty());
}

#[test]
fn admission_voice_requires_a_connected_session_and_omits_idle_delivery() {
    let (sender, receiver) = codenomad_client::bounded(1);
    let mut s = crate::init();
    s.commands = Some(sender);
    s.draft = TextEdit::new("typed draft");
    s.stream_offline = true;
    s.phase = Phase::StreamDisconnected { running: false };
    assert!(can_send(&s));
    assert!(send_voice_prompt(&mut s, "via voice").is_err());
    assert!(receiver.is_empty());

    s.stream_offline = false;
    s.phase = Phase::Ready;
    assert_eq!(send_voice_prompt(&mut s, "via voice"), Ok("submitted"));
    let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
        panic!("expected prompt");
    };
    assert_eq!(prompt.delivery, None);
    assert_eq!(prompt.resume, None);
}

#[test]
fn admission_queued_voice_follow_up_does_not_resume_the_session() {
    let (sender, receiver) = codenomad_client::bounded(1);
    let mut s = crate::init();
    s.phase = Phase::Streaming;
    s.commands = Some(sender);
    crate::settings::fixture_settings(&s, serde_json::json!({"followUpBehavior": "queue"}));
    assert_eq!(send_voice_prompt(&mut s, "via voice"), Ok("queued"));
    let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
        panic!("expected prompt");
    };
    assert_eq!(prompt.delivery, Some(Delivery::Queue));
    assert_eq!(prompt.resume, Some(false));
}

#[test]
fn voice_prompt_waits_for_receipt_and_keeps_the_typed_draft() {
    let (sender, receiver) = codenomad_client::bounded(2);
    let mut s = crate::init();
    s.phase = Phase::Ready;
    s.commands = Some(sender);
    s.draft = TextEdit::new("typed draft");
    assert!(send_voice_prompt(&mut s, "via voice").is_ok());
    let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
        panic!("expected prompt")
    };
    let id = prompt.id.unwrap();
    assert!(send_voice_prompt(&mut s, "via voice").is_err());
    acknowledge(&mut s, &id, PromptOutcome::Unconfirmed);
    assert!(send_voice_prompt(&mut s, "via voice").is_err());
    assert!(receiver.is_empty());
    assert_eq!(s.draft.text, "typed draft");
    confirm_unconfirmed_id(&mut s, &id);
    assert!(send_voice_prompt(&mut s, "another prompt").is_ok());
    assert_eq!(s.draft.text, "typed draft");
}

#[test]
fn send_attaches_voice_and_worktree_session_instructions_to_prompt_slash_and_shell() {
    let mut s = crate::init();
    crate::gallery::shell::fixture(&mut s);
    let (sender, receiver) = codenomad_client::bounded(4);
    s.commands = Some(sender);
    s.phase = Phase::Ready;
    let backend = crate::backend::Backend {
        workspace: "ws_inst".into(),
        session: "ses_inst".into(),
        ..crate::backend::Backend::unauthenticated("http://127.0.0.1:1/").unwrap()
    };
    crate::git::connected(&mut s, &backend);
    crate::git::fixture_inventory(
        &mut s,
        codenomad_client::git::Worktrees {
            repository: codenomad_client::git::Repository::Git,
            default_directory: Some("/repo/.codenomad/worktrees".into()),
            non_removable: Default::default(),
            trees: vec![codenomad_client::git::Worktree {
                slug: "root".into(),
                label: None,
                directory: "/repo".into(),
                service_directory: None,
                branch: Some("main".into()),
                head: None,
                missing: false,
            }],
        },
    );
    s.transcript_display.messages.speech.conversation_mode = true;
    s.draft = TextEdit::new("hello world");
    let mut rt = Runtime::new(s, crate::view, (800.0, 600.0), Env::new(false, 1.0));

    // 1. Regular prompt carries voice_mode = true and default worktree directory.
    rt.update(|s, tx| send(s, tx, false));
    let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
        panic!("expected Command::Prompt");
    };
    assert_eq!(
        prompt.instructions,
        Some(
            codenomad_client::session_instructions::SessionInstructions {
                voice_mode: true,
                default_worktree_directory: Some("/repo/.codenomad/worktrees".into()),
            }
        )
    );
    acknowledge(
        &mut rt.state,
        prompt.id.as_deref().unwrap(),
        PromptOutcome::Confirmed(prompt.id.clone().unwrap()),
    );

    // 2. Slash command carries updated voice_mode = false and worktree directory.
    rt.state
        .transcript_display
        .messages
        .speech
        .conversation_mode = false;
    rt.state.composer.picker.add_test_command("review");
    rt.state.draft = TextEdit::new("/review src");
    rt.update(|s, tx| send(s, tx, false));
    let Command::Slash {
        attempt,
        instructions,
        ..
    } = receiver.try_recv().unwrap()
    else {
        panic!("expected Command::Slash");
    };
    assert_eq!(
        instructions,
        Some(
            codenomad_client::session_instructions::SessionInstructions {
                voice_mode: false,
                default_worktree_directory: Some("/repo/.codenomad/worktrees".into()),
            }
        )
    );
    acknowledge(
        &mut rt.state,
        &attempt,
        PromptOutcome::Confirmed(attempt.clone()),
    );

    // 3. Shell command carries current voice_mode and worktree directory.
    rt.state
        .transcript_display
        .messages
        .speech
        .conversation_mode = true;
    rt.state.composer.shell_mode = true;
    rt.state.draft = TextEdit::new("git status");
    rt.update(|s, tx| send(s, tx, false));
    let Command::Shell { instructions, .. } = receiver.try_recv().unwrap() else {
        panic!("expected Command::Shell");
    };
    assert_eq!(
        instructions,
        Some(
            codenomad_client::session_instructions::SessionInstructions {
                voice_mode: true,
                default_worktree_directory: Some("/repo/.codenomad/worktrees".into()),
            }
        )
    );
}

#[test]
fn queued_input_timeout_restores_draft_and_reports_send_error() {
    let (sender, receiver) = codenomad_client::bounded(1);
    sender.try_send(Command::SyncInbox(1)).unwrap();
    let mut s = crate::init();
    s.phase = Phase::Streaming;
    s.commands = Some(sender);
    s.draft = TextEdit::new("stuck on full pipe");
    let mut rt = Runtime::new(s, crate::view, (600.0, 600.0), Env::new(false, 1.0));
    rt.update(|s, tx| send(s, tx, false));
    assert!(rt.state.composer.input_waiting());
    assert!(rt.state.composer.pending());
    assert!(!rt.state.composer.send_error);

    rt.state.composer.expire_queued_input_for_test();
    rt.update(|s, tx| assert!(poll_queued_input(s, tx)));
    assert!(!rt.state.composer.input_waiting());
    assert!(!rt.state.composer.pending());
    assert!(rt.state.composer.send_error);
    assert_eq!(rt.state.draft.text, "stuck on full pipe");
    assert!(matches!(receiver.try_recv(), Ok(Command::SyncInbox(1))));
    assert!(receiver.is_empty());
    assert!(can_send(&rt.state));
}

#[test]
fn enter_send_reports_error_when_transport_failed_or_pipe_closed() {
    // 1. Phase::Failed: Enter (`send`) must surface send_error and keep the draft.
    let (sender, _receiver) = codenomad_client::bounded(1);
    let mut s = crate::init();
    s.phase = Phase::Failed;
    s.commands = Some(sender);
    s.draft = TextEdit::new("offline message");
    let mut tx = Tx::default();
    send(&mut s, &mut tx, false);
    assert!(s.composer.send_error);
    assert_eq!(s.draft.text, "offline message");

    // 2. Closed command pipe: Enter (`send`) and `send_button` must surface send_error and keep the draft.
    let (sender, receiver) = codenomad_client::bounded(1);
    drop(receiver);
    let mut s = crate::init();
    s.phase = Phase::Ready;
    s.commands = Some(sender);
    s.draft = TextEdit::new("closed pipe message");
    send(&mut s, &mut tx, false);
    assert!(s.composer.send_error);
    assert_eq!(s.draft.text, "closed pipe message");
}

#[test]
fn renew_scope_unblocks_stale_message_prune_confirmation() {
    let (sender, _receiver) = codenomad_client::bounded(4);
    let mut s = crate::init();
    s.phase = Phase::Ready;
    s.commands = Some(sender);
    s.draft = TextEdit::new("send after scope renewal");
    let scope = s.input_scope.clone();
    s.transcript_display
        .messages
        .fixture_turn_confirmation(&scope);
    assert!(s.transcript_display.messages.pending());
    assert!(!can_send(&s));

    // Renewing scope (e.g. Event::Connected) dismisses the confirmation dialog and must unblock send.
    drop(scope);
    s.renew_scope();
    assert!(!s.transcript_display.messages.pending());
    assert!(can_send(&s));
    let mut tx = Tx::default();
    assert!(crate::chat::message_actions::poll(&mut s, &mut tx));
    assert!(!s.transcript_display.messages.pending());
}

#[test]
fn a_failed_send_owes_the_keyboard_only_to_the_field_which_had_it() {
    for (focused, moved, touch, owed) in [
        (true, false, false, true),
        (false, false, false, false),
        (true, true, false, false),
        (true, false, true, false),
    ] {
        let (sender, receiver) = codenomad_client::bounded(1);
        let mut s = crate::init();
        s.phase = Phase::Ready;
        s.commands = Some(sender);
        s.draft = TextEdit::new("Original");
        s.shell.touch_override = touch;
        let size = if touch {
            (390.0, 800.0)
        } else {
            (900.0, 700.0)
        };
        let mut rt = Runtime::new(s, crate::view, size, Env::new(false, 1.0));
        rt.frame(1.0 / 60.0);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.shell.touch(), touch);
        rt.update(|_, tx| {
            tx.focus(if focused { "composer" } else { "history" }, false);
        });
        rt.frame(1.0 / 60.0);
        rt.update(|s, tx| send(s, tx, false));
        if moved {
            rt.state.renew_scope();
        }
        let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
            panic!("expected prompt")
        };
        acknowledge(&mut rt.state, &prompt.id.unwrap(), PromptOutcome::Rejected);
        assert_eq!(rt.state.draft.text, "Original");
        assert_eq!(
            rt.state.composer.owes_focus, owed,
            "focused {focused}, moved {moved}, touch {touch}"
        );
    }
}
