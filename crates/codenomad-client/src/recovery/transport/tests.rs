use super::super::{Input, ReadingLane, reader::reader_event_deferred, receipts};
use super::{
    settle::{close_and_reject_queued, finish_authentication_required, settle_departing_transport},
    wake::{DELTA_WAKE_INTERVAL, WakeCoalescer},
};
use crate::{
    backend::Backend,
    content,
    runtime::Instant,
    transport::{Command, Event, PromptOutcome},
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    time::Duration,
};

#[test]
fn reader_stop_refuses_commands_on_both_admission_queues() {
    let (commands_tx, commands) = crate::bounded(2);
    let (forward_tx, forward_rx) = crate::bounded(2);
    let (finished, forward_done) = crate::bounded(1);
    let (out, events) = crate::bounded(4);
    let wake: crate::Wake = Arc::new(|| {});
    let prompt = |id: &str| {
        Command::Prompt(crate::prompt::Prompt {
            id: Some(id.to_owned()),
            text: "not yet sent".into(),
            ..Default::default()
        })
    };
    forward_tx
        .try_send(Input::Command(prompt("forwarded")))
        .unwrap();
    forward_tx
        .try_send(Input::ShellSettled(
            1,
            "already_rejected".into(),
            receipts::ShellSettlement::Outcome(PromptOutcome::Rejected),
        ))
        .unwrap();
    commands_tx.try_send(prompt("queued")).unwrap();
    drop(finished);
    futures_lite::future::block_on(close_and_reject_queued(
        &commands,
        &forward_rx,
        &forward_done,
        &out,
        &wake,
        ("ses_active", 1),
        [("already_rejected".into(), Arc::new(AtomicBool::new(true)))].into(),
    ));
    for id in ["forwarded", "already_rejected", "queued"] {
        assert!(matches!(events.try_recv().unwrap(),
            Event::PromptAcknowledged { attempted, outcome: PromptOutcome::Rejected } if attempted == id
        ));
    }
    assert!(events.is_empty());
}

#[test]
fn close_drains_inbox_and_waits_for_an_admitted_shell_receipt() {
    futures_lite::future::block_on(async {
        let (tx, rx) = crate::bounded(2);
        let (out, events) = crate::bounded(4);
        let wake: crate::Wake = Arc::new(|| {});
        tx.try_send(Input::Native(
            1,
            0,
            0,
            serde_json::json!({
                "type":"session.inbox.cancelled",
                "data":{"sessionID":"ses_active","inboxID":"msg_prompt"},
            }),
        ))
        .unwrap();
        futures_lite::future::zip(
            settle_departing_transport(
                &rx,
                std::future::ready(()),
                [("msg_shell".into(), Default::default())].into(),
                &out,
                &wake,
                ("ses_active", 1),
            ),
            async {
                assert!(matches!(events.recv().await.unwrap(),
                    Event::InboxDelta(crate::inbox::InboxDelta::Removed(id)) if id == "msg_prompt"
                ));
                tx.send(Input::ShellSettled(
                    1,
                    "msg_shell".into(),
                    receipts::ShellSettlement::Outcome(PromptOutcome::Confirmed(
                        "msg_shell".into(),
                    )),
                ))
                .await
                .unwrap();
            },
        )
        .await;
        assert!(matches!(events.try_recv().unwrap(),
            Event::PromptAcknowledged { attempted, outcome: PromptOutcome::Confirmed(_) }
            if attempted == "msg_shell"
        ));
    });
}

#[test]
fn auth_close_preserves_inbox_evidence_for_the_current_session_and_epoch() {
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.session = "ses_active".into();
    let (_command, commands) = crate::bounded(1);
    let (tx, rx) = crate::bounded(4);
    let (finished, forward_done) = crate::bounded(1);
    let (out, events) = crate::bounded(4);
    let wake: crate::Wake = Arc::new(|| {});
    for (epoch, session, id) in [
        (1, "ses_active", "msg_stale"),
        (2, "ses_other", "msg_foreign"),
        (2, "ses_active", "msg_accepted"),
    ] {
        tx.try_send(Input::Native(
            epoch,
            1,
            0,
            serde_json::json!({
                "type": "session.inbox.cancelled",
                "data": {"sessionID":session, "inboxID":id},
            }),
        ))
        .unwrap();
    }
    drop(finished);
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(async {
            futures_lite::future::zip(
            finish_authentication_required(
                &commands,
                &rx,
                &forward_done,
                &out,
                &wake,
                (&backend, 2),
                true,
                [("msg_shell".into(), Default::default())].into(),
            ),
            async {
                assert!(matches!(events.recv().await.unwrap(),
                    Event::InboxDelta(crate::inbox::InboxDelta::Removed(id)) if id == "msg_accepted"
                ));
                tx.send(Input::ShellSettled(
                    2,
                    "msg_shell".into(),
                    receipts::ShellSettlement::AuthExpired {
                        outcome: PromptOutcome::Rejected,
                        confirmed: true,
                    },
                ))
                .await
                .unwrap();
            },
        )
        .await;
        });
    assert!(matches!(
        events.try_recv().unwrap(),
        Event::PromptAcknowledged { attempted, outcome: PromptOutcome::Rejected } if attempted == "msg_shell"
    ));
    assert!(matches!(
        events.try_recv().unwrap(),
        Event::AuthenticationRequired(_)
    ));
    assert!(events.is_empty());
}

#[test]
fn wake_coalescer_preserves_first_token_coalesces_burst_at_60hz_and_flushes_terminals() {
    use std::sync::atomic::AtomicUsize;

    let wakes = Arc::new(AtomicUsize::new(0));
    let wake_count = wakes.clone();
    let wake: crate::Wake = Arc::new(move || {
        wake_count.fetch_add(1, SeqCst);
    });
    let mut coalescer = WakeCoalescer::default();
    let t0 = Instant::now();

    // First token wakes immediately (0 ms latency).
    assert!(coalescer.should_wake_now(t0));
    assert!(coalescer.deadline().is_none());

    // Subsequent rapid deltas inside the 16 ms window are coalesced.
    for ms in 1..16 {
        assert!(!coalescer.should_wake_now(t0 + Duration::from_millis(ms)));
        assert_eq!(coalescer.deadline(), Some(t0 + DELTA_WAKE_INTERVAL));
    }
    assert!(!coalescer.flush_if_due(t0 + Duration::from_millis(15), &wake));
    assert_eq!(wakes.load(SeqCst), 0);

    // At 16 ms, one coalesced wake fires.
    assert!(coalescer.flush_if_due(t0 + DELTA_WAKE_INTERVAL, &wake));
    assert_eq!(wakes.load(SeqCst), 1);
    assert!(coalescer.deadline().is_none());

    // Another burst followed by a terminal event flushes immediately and resets first-token window.
    assert!(!coalescer.should_wake_now(t0 + Duration::from_millis(18)));
    assert!(!coalescer.should_wake_now(t0 + Duration::from_millis(20)));
    assert!(coalescer.flush_now(&wake));
    assert_eq!(wakes.load(SeqCst), 2);
    assert!(coalescer.deadline().is_none());

    // After terminal flush, the next stream's very first delta wakes immediately again.
    assert!(coalescer.should_wake_now(t0 + Duration::from_millis(21)));
}

#[test]
fn reader_event_deferred_coalesces_when_space_available_and_wakes_on_backpressure() {
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize};

    futures_lite::future::block_on(async {
        let wakes = Arc::new(AtomicUsize::new(0));
        let wake_count = wakes.clone();
        let wake: crate::Wake = Arc::new(move || {
            wake_count.fetch_add(1, SeqCst);
        });
        let (out_tx, _out_rx) = crate::bounded(4);
        let (events_tx, events_rx) = crate::bounded(3);
        let (_demand, observer) = super::super::demand::open();
        let reading = ReadingLane {
            demand: observer,
            events: events_tx,
            connection: Arc::new(AtomicU64::new(1)),
            revoked: Arc::new(AtomicBool::new(false)),
            on_session_deleted: None,
        };
        for i in 0..3 {
            let (ok, woke_now) = reader_event_deferred(
                Some(&reading),
                0,
                &out_tx,
                &wake,
                Event::Text(
                    "m1".into(),
                    content::TextEvent::Delta {
                        ordinal: Some(0),
                        text: format!("tok{i}"),
                    },
                ),
            )
            .await;
            assert!(ok);
            assert!(
                !woke_now,
                "buffered deltas must not wake while channel has room"
            );
        }
        assert_eq!(wakes.load(SeqCst), 0);

        // 4th send hits channel capacity -> must wake consumer immediately and deliver once drained.
        let send_4 = reader_event_deferred(
            Some(&reading),
            0,
            &out_tx,
            &wake,
            Event::Text(
                "m1".into(),
                content::TextEvent::Delta {
                    ordinal: Some(0),
                    text: "tok3".into(),
                },
            ),
        );
        let drain_one = async {
            let _ = events_rx.recv().await.unwrap();
        };
        let ((ok, woke_now), ()) = futures_lite::future::zip(send_4, drain_one).await;
        assert!(ok);
        assert!(
            woke_now,
            "full bounded channel must wake immediately to prevent stalls"
        );
        assert!(wakes.load(SeqCst) >= 1);
    });
}

#[test]
fn agent_control_lane_routes_session_model_and_agent_selection_events() {
    use super::native_events::agent_control_lane;
    use crate::transport::AgentLane;

    assert_eq!(
        agent_control_lane("session.model.selected"),
        Some(AgentLane::Session)
    );
    assert_eq!(
        agent_control_lane("session.agent.selected"),
        Some(AgentLane::Session)
    );
    assert_eq!(
        agent_control_lane("permission.asked"),
        Some(AgentLane::Permissions)
    );
    assert_eq!(agent_control_lane("form.created"), Some(AgentLane::Forms));
    assert_eq!(agent_control_lane("session.text.delta"), None);
}
