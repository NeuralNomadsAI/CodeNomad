use super::*;
use crate::Phase;
use codenomad_client::transport::Event;

#[test]
fn unconfirmed_queued_prompt_reconciles_on_authoritative_inbox_and_confirmed_cancel() {
    let mut state = crate::init();
    state.phase = crate::Phase::Streaming;
    let backend = Backend {
        client: codenomad_client::http::Http::new().unwrap(),
        base: "http://127.0.0.1:9/".into(),
        workspace: "ws-queue".into(),
        session: "ses-queue".into(),
        client_id: "fixture".into(),
        session_directory: Some("/project".into()),
        fresh_mode: false,
    };
    state.transcript_display.queue.bind(backend.clone());
    let (cmd_tx, cmd_rx) = bounded(4);
    let (ev_tx, ev_rx) = bounded(8);
    state.commands = Some(cmd_tx);
    state.incoming = Some(ev_rx);
    state.draft = rune::edit::TextEdit::new("Queued follow-up");
    let mut rt = Runtime::new(state, crate::view, (900.0, 640.0), Env::new(false, 1.0));

    // Send while streaming (Delivery::Steer with optimistic row) and lose the HTTP ACK.
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let crate::transport::Command::Prompt(prompt) = cmd_rx.try_recv().unwrap() else {
        panic!("expected steer prompt command");
    };
    let attempt_id = prompt.id.expect("steer prompt must carry an attempt id");
    rt.update(|s, _| {
        crate::composer::acknowledge(s, &attempt_id, crate::transport::PromptOutcome::Unconfirmed);
    });
    assert_eq!(
        rt.state.composer.unconfirmed_id(),
        Some(attempt_id.as_str())
    );
    assert_eq!(rt.state.draft.text, "Queued follow-up");
    assert!(!crate::composer::can_send(&rt.state));

    // Authoritative inbox containing the attempt replaces the optimistic row, confirms receipt,
    // and clears the duplicate draft.
    ev_tx
        .try_send(Event::Inbox {
            items: vec![queued(&attempt_id, Delivery::Steer, "Queued follow-up")],
            authoritative: true,
            fence: None,
        })
        .unwrap();
    rt.update(|s, _| {
        assert!(crate::chat::events::poll_chat(s, 8));
    });
    assert_eq!(rt.state.composer.unconfirmed_id(), None);
    assert!(rt.state.draft.text.is_empty());
    assert_eq!(rt.state.transcript_display.queue.items().len(), 1);
    assert!(rt.state.messages.is_empty());

    // Even if a confirmed cancel settles while an unconfirmed Delivery::Queue lock matches that ID,
    // poll unlocks the conversation so it never deadlocks.
    rt.state.draft = rune::edit::TextEdit::new("Second queued follow-up");
    rt.update(|s, tx| crate::composer::send(s, tx, true));
    let crate::transport::Command::Prompt(second) = cmd_rx.try_recv().unwrap() else {
        panic!("expected second queued prompt command");
    };
    let second_id = second.id.expect("second prompt must carry an attempt id");
    rt.update(|s, _| {
        crate::composer::acknowledge(s, &second_id, crate::transport::PromptOutcome::Unconfirmed);
    });
    assert_eq!(rt.state.composer.unconfirmed_id(), Some(second_id.as_str()));
    let (cancel_tx, _cancel_rx) = bounded(1);
    let (done_tx, done_rx) = bounded(1);
    rt.state.transcript_display.queue.busy = Some(Job {
        owner: backend,
        cancel: cancel_tx,
        returned: done_rx,
        suspended: false,
        draft_at_start: crate::chat::message_actions::empty_draft_snapshot(),
    });
    done_tx
        .try_send(Ok(Outcome::Removed {
            id: second_id.clone(),
        }))
        .unwrap();
    rt.update(|s, tx| {
        assert!(poll(s, tx));
    });
    assert_eq!(rt.state.composer.unconfirmed_id(), None);
    assert!(rt.state.draft.text.is_empty());

    // An external cancel delta for an unconfirmed prompt never seen in the local queue must also
    // unlock the conversation and remove any orphaned optimistic row.
    while cmd_rx.try_recv().is_ok() {}
    rt.state.draft = rune::edit::TextEdit::new("Third follow-up");
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let crate::transport::Command::Prompt(third) = cmd_rx.try_recv().unwrap() else {
        panic!("expected third steer prompt command");
    };
    let third_id = third.id.expect("third prompt must carry an attempt id");
    rt.update(|s, _| {
        crate::composer::acknowledge(s, &third_id, crate::transport::PromptOutcome::Unconfirmed);
    });
    assert_eq!(rt.state.composer.unconfirmed_id(), Some(third_id.as_str()));
    ev_tx
        .try_send(Event::InboxDelta(
            codenomad_client::inbox::InboxDelta::Removed(third_id.clone()),
        ))
        .unwrap();
    rt.update(|s, _| {
        assert!(crate::chat::events::poll_chat(s, 8));
    });
    assert_eq!(rt.state.composer.unconfirmed_id(), None);
    assert!(rt.state.draft.text.is_empty());
    assert!(rt.state.messages.is_empty());

    // A Steer prompt whose HTTP Confirmed ACK arrives before Event::InboxDelta(Upsert) must still
    // replace its optimistic row with the queued inbox item and expose queue controls.
    rt.state.draft = rune::edit::TextEdit::new("Steer ACK before SSE");
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let crate::transport::Command::Prompt(fourth) = cmd_rx.try_recv().unwrap() else {
        panic!("expected fourth steer prompt command");
    };
    let fourth_id = fourth.id.expect("fourth prompt must carry an attempt id");
    rt.update(|s, _| {
        crate::composer::acknowledge(
            s,
            &fourth_id,
            crate::transport::PromptOutcome::Confirmed(fourth_id.clone()),
        );
    });
    assert_eq!(rt.state.composer.optimistic_id(), Some(fourth_id.as_str()));
    ev_tx
        .try_send(Event::InboxDelta(
            codenomad_client::inbox::InboxDelta::Upsert(queued(
                &fourth_id,
                Delivery::Steer,
                "Steer ACK before SSE",
            )),
        ))
        .unwrap();
    rt.update(|s, _| {
        assert!(crate::chat::events::poll_chat(s, 8));
    });
    assert_eq!(rt.state.composer.optimistic_id(), None);
    assert!(rt.state.messages.is_empty());
    assert!(
        rt.state
            .transcript_display
            .queue
            .items()
            .iter()
            .any(|item| item.id == fourth_id)
    );

    // Consecutive Steer prompts A then B before A's InboxDelta arrives must keep A tracked as
    // optimistic so A's Upsert replaces A's optimistic row instead of hiding A from the queue.
    rt.state.draft = rune::edit::TextEdit::new("Steer A");
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let crate::transport::Command::Prompt(steer_a) = cmd_rx.try_recv().unwrap() else {
        panic!("expected steer A prompt command");
    };
    let steer_a_id = steer_a.id.expect("steer A id");
    rt.update(|s, _| {
        crate::composer::acknowledge(
            s,
            &steer_a_id,
            crate::transport::PromptOutcome::Confirmed(steer_a_id.clone()),
        );
    });
    rt.state.draft = rune::edit::TextEdit::new("Steer B");
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let crate::transport::Command::Prompt(steer_b) = cmd_rx.try_recv().unwrap() else {
        panic!("expected steer B prompt command");
    };
    let steer_b_id = steer_b.id.expect("steer B id");
    ev_tx
        .try_send(Event::InboxDelta(
            codenomad_client::inbox::InboxDelta::Upsert(queued(
                &steer_a_id,
                Delivery::Steer,
                "Steer A",
            )),
        ))
        .unwrap();
    rt.update(|s, _| {
        assert!(crate::chat::events::poll_chat(s, 8));
    });
    assert!(!rt.state.composer.is_optimistic(&steer_a_id));
    assert!(rt.state.composer.is_optimistic(&steer_b_id));
    assert!(!rt.state.messages.iter().any(|row| row.id == steer_a_id));
    assert!(
        rt.state
            .transcript_display
            .queue
            .items()
            .iter()
            .any(|item| item.id == steer_a_id)
    );

    // A hidden tab receiving Event::InboxDelta(Removed) for an unconfirmed prompt clears its lock
    // and duplicate draft without mutating suspended queue rows.
    rt.update(|s, _| {
        crate::composer::acknowledge(s, &steer_b_id, crate::transport::PromptOutcome::Unconfirmed);
    });
    assert_eq!(
        rt.state.composer.unconfirmed_id(),
        Some(steer_b_id.as_str())
    );
    let queue_len_before = rt.state.transcript_display.queue.items().len();
    ev_tx
        .try_send(Event::InboxDelta(
            codenomad_client::inbox::InboxDelta::Removed(steer_b_id.clone()),
        ))
        .unwrap();
    rt.update(|s, _| {
        assert!(crate::chat::events::poll_hidden_chat(s, 8, false).0);
    });
    assert_eq!(rt.state.composer.unconfirmed_id(), None);
    assert!(rt.state.draft.text.is_empty());
    assert!(!rt.state.messages.iter().any(|row| row.id == steer_b_id));
    assert_eq!(
        rt.state.transcript_display.queue.items().len(),
        queue_len_before
    );

    // An external cancel buffered in the active reader channel right before tab suspension must
    // still settle the unconfirmed lock when chat::reader::suspend drains the channel.
    let (reader, lane) = crate::chat::reader::Reader::fixture_open();
    let generation = reader.generation();
    rt.state.reader = Some(reader);
    rt.state.draft = rune::edit::TextEdit::new("Cancel before suspend");
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let crate::transport::Command::Prompt(fifth) = cmd_rx.try_recv().unwrap() else {
        panic!("expected fifth prompt command");
    };
    let fifth_id = fifth.id.expect("fifth prompt id");
    rt.update(|s, _| {
        crate::composer::acknowledge(s, &fifth_id, crate::transport::PromptOutcome::Unconfirmed);
    });
    assert_eq!(rt.state.composer.unconfirmed_id(), Some(fifth_id.as_str()));
    lane.events
        .try_send((
            generation,
            0,
            Event::InboxDelta(codenomad_client::inbox::InboxDelta::Removed(
                fifth_id.clone(),
            )),
        ))
        .unwrap();
    rt.update(|s, _| {
        crate::chat::reader::suspend(s);
    });
    assert_eq!(rt.state.composer.unconfirmed_id(), None);
    assert!(rt.state.draft.text.is_empty());
    assert!(!rt.state.messages.iter().any(|row| row.id == fifth_id));
}

#[test]
fn prompt_sent_while_streaming_clears_pending_card_when_committed_message_arrives() {
    let mut state = crate::init();
    state.phase = Phase::Streaming;
    let (cmd_tx, cmd_rx) = crate::bounded(8);
    let (ev_tx, ev_rx) = crate::bounded(16);
    state.commands = Some(cmd_tx);
    state.incoming = Some(ev_rx);
    state.draft = rune::edit::TextEdit::new("Message envoyé pendant un tour");

    let mut rt = Runtime::new(
        state,
        |s, cx| crate::strings::with_locale("fr", || crate::view(s, cx)),
        (960.0, 760.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // 1. Send during busy turn -> confirmed queued item renders as pending prompt card.
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let crate::transport::Command::Prompt(cmd) = cmd_rx.try_recv().unwrap() else {
        panic!("expected prompt command");
    };
    let prompt_id = cmd.id.expect("prompt id");
    rt.update(|s, _| {
        crate::composer::acknowledge(
            s,
            &prompt_id,
            crate::transport::PromptOutcome::Confirmed(prompt_id.clone()),
        );
    });
    ev_tx
        .try_send(Event::InboxDelta(
            codenomad_client::inbox::InboxDelta::Upsert(queued(
                &prompt_id,
                Delivery::Steer,
                "Message envoyé pendant un tour",
            )),
        ))
        .unwrap();
    rt.update(|s, _| {
        assert!(crate::chat::events::poll_chat(s, 8));
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.transcript_display.queue.items().len(), 1);
    assert!(
        rt.find(&format!("queued-remove-{prompt_id}")).is_some(),
        "pending prompt card must render its Remove button while queued"
    );

    // 2. Committed user message arrives via Event::Message (even if InboxDelta::Removed was missed).
    ev_tx
        .try_send(Event::Message(crate::Message {
            id: prompt_id.clone(),
            role: "user".into(),
            body: "Message envoyé pendant un tour".into(),
            parts: vec![],
            usage: None,
            completed: true,
        }))
        .unwrap();
    rt.update(|s, _| {
        assert!(crate::chat::events::poll_chat(s, 8));
    });
    rt.frame(1.0 / 60.0);

    assert!(
        rt.state.transcript_display.queue.items().is_empty(),
        "P0-2: committed Event::Message must purge the matching pending prompt from queue"
    );
    assert!(
        rt.find(&format!("queued-remove-{prompt_id}")).is_none(),
        "P0-2: pending prompt card actions must disappear once the message is committed"
    );
    assert!(
        rt.state.messages.iter().any(|row| row.id == prompt_id),
        "P0-2: delivered message must appear in committed transcript rows"
    );
}
