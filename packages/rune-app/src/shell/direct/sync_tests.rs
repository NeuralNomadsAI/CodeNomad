use super::{
    View, back_to_inbox, open_thread, poll,
    tests::{agent_msg, desktop_runtime, make_thread},
    view,
};
use crate::backend::Backend;
use codenomad_client::direct::MessageKind;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[test]
fn targeted_direct_update_preserves_other_thread_read_state_and_switching_cancels_slow_fetch() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = format!("http://{}", listener.local_addr().unwrap());
    let (a_arrived_tx, a_arrived_rx) = std::sync::mpsc::channel::<()>();
    let (release_a_tx, release_a_rx) = std::sync::mpsc::channel::<()>();
    let a_requests = Arc::new(AtomicUsize::new(0));
    let b_requests = Arc::new(AtomicUsize::new(0));
    let a_req_srv = a_requests.clone();
    let b_req_srv = b_requests.clone();

    let server = std::thread::spawn(move || {
        let release_a_rx = Arc::new(std::sync::Mutex::new(release_a_rx));
        for stream in listener.incoming().take(8) {
            let Ok(mut sock) = stream else { break };
            let a_arrived_tx = a_arrived_tx.clone();
            let release_a_rx = release_a_rx.clone();
            let a_req_srv = a_req_srv.clone();
            let b_req_srv = b_req_srv.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                let n = sock.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                if first_line.starts_with("GET /api/direct/threads/dth_a ") {
                    a_req_srv.fetch_add(1, Ordering::SeqCst);
                    let _ = a_arrived_tx.send(());
                    let _ = release_a_rx
                        .lock()
                        .unwrap()
                        .recv_timeout(std::time::Duration::from_secs(30));
                    let body = serde_json::json!({
                        "thread": make_thread(
                            "dth_a",
                            "Thread A",
                            0,
                            vec![agent_msg(
                                "dth_a",
                                "dmsg_a1",
                                MessageKind::Update,
                                "A body",
                                vec![],
                                None,
                            )],
                        )
                    })
                    .to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes());
                } else if first_line.starts_with("GET /api/direct/threads/dth_b ") {
                    b_req_srv.fetch_add(1, Ordering::SeqCst);
                    let body = serde_json::json!({
                        "thread": make_thread(
                            "dth_b",
                            "Thread B",
                            0,
                            vec![agent_msg(
                                "dth_b",
                                "dmsg_b1",
                                MessageKind::Update,
                                "B body",
                                vec![],
                                None,
                            )],
                        )
                    })
                    .to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes());
                } else {
                    let body = r#"{"threads":[]}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes());
                }
            });
        }
    });

    let mut rt = desktop_runtime((1100.0, 800.0));
    let backend = Backend::unauthenticated(&addr).unwrap();
    let other_backend = Backend::unauthenticated("http://127.0.0.1:4299/").unwrap();

    // 1. Targeted DirectThreadUpdated for dth_b must not clear dth_a's last_read_sent or reload dth_a,
    //    and updates tagged with another backend must be ignored completely.
    rt.update(|s, tx| {
        s.reads = crate::platform::reads::Reads::with_shared_limit(1);
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend.clone());
        }
        s.shell.direct.bound = Some(backend.clone());
        s.shell.direct.opened = true;
        s.shell.direct.list_loaded = true;
        s.shell.direct.list_dirty = false;
        s.shell.direct.view = View::Thread("dth_a".into());
        s.shell
            .direct
            .last_read_sent
            .insert("dth_a".into(), "dmsg_a1".into());
        s.shell
            .direct
            .last_read_sent
            .insert("dth_b".into(), "dmsg_b1".into());

        // Cross-backend full invalidation for another server must not affect active backend.
        crate::settings::invalidate_direct_all(s, &other_backend);
        poll(s, tx);
        assert_eq!(
            s.shell
                .direct
                .last_read_sent
                .get("dth_a")
                .map(String::as_str),
            Some("dmsg_a1"),
            "updates for another backend must not clear active backend read state"
        );
        assert!(
            s.shell.direct.list_in_flight.is_none() && !s.shell.direct.list_dirty,
            "updates for another backend must not refresh active backend list"
        );

        crate::settings::invalidate_direct_thread(s, &backend, "dth_b");
        poll(s, tx);

        assert!(
            s.shell.direct.list_in_flight.is_some(),
            "targeted update for dth_b must still refresh the inbox list"
        );
        assert_eq!(
            s.shell
                .direct
                .last_read_sent
                .get("dth_a")
                .map(String::as_str),
            Some("dmsg_a1"),
            "targeted update for dth_b must preserve dth_a last_read_sent"
        );
        assert!(
            !s.shell.direct.last_read_sent.contains_key("dth_b"),
            "targeted update for dth_b must clear dth_b last_read_sent"
        );
        assert!(
            s.shell.direct.thread_dirty.is_none() && s.shell.direct.thread_in_flight.is_none(),
            "targeted update for dth_b must not reload active thread dth_a"
        );
        // Cancel the list refresh so the single shared permit is free for the next step.
        s.shell.direct.list_in_flight = None;
        s.shell.direct.list_dirty = false;
    });

    // 2. With a single shared read permit, switching from blocked dth_a to dth_b cancels dth_a
    //    and loads dth_b immediately without waiting for dth_a to finish.
    rt.update(|s, tx| {
        open_thread(s, "dth_a".into(), tx);
        poll(s, tx);
        assert_eq!(
            s.shell
                .direct
                .thread_in_flight
                .as_ref()
                .map(|f| f.thread_id.as_str()),
            Some("dth_a")
        );
    });
    a_arrived_rx
        .recv_timeout(std::time::Duration::from_secs(3))
        .expect("dth_a request should reach server and block");

    rt.update(|s, tx| {
        open_thread(s, "dth_b".into(), tx);
        poll(s, tx);
        assert_eq!(
            s.shell
                .direct
                .thread_in_flight
                .as_ref()
                .map(|f| f.thread_id.as_str()),
            Some("dth_b")
        );
    });

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    let mut loaded_b = false;
    while std::time::Instant::now() < deadline && !loaded_b {
        rt.update(|s, tx| {
            poll(s, tx);
            loaded_b = s.shell.direct.details.contains_key("dth_b");
        });
        if !loaded_b {
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
    }
    assert!(
        loaded_b,
        "dth_b must load while dth_a is still blocked on the server"
    );
    assert_eq!(b_requests.load(Ordering::SeqCst), 1);

    // 3. Full invalidation (reconnect/overflow) clears all last_read_sent and reloads active dth_b,
    //    and returning to Inbox or closing the panel cancels in-flight thread fetches cleanly.
    rt.update(|s, tx| {
        s.shell
            .direct
            .last_read_sent
            .insert("dth_b".into(), "dmsg_b1".into());
        crate::settings::invalidate_direct_all(s, &backend);
        poll(s, tx);
        assert!(s.shell.direct.last_read_sent.is_empty());
        assert_eq!(
            s.shell
                .direct
                .thread_in_flight
                .as_ref()
                .map(|f| f.thread_id.as_str()),
            Some("dth_b")
        );
        back_to_inbox(s, tx);
        assert!(s.shell.direct.thread_in_flight.is_none());
        assert!(s.shell.direct.thread_dirty.is_none());
        assert!(s.shell.direct.thread_error.is_none());

        open_thread(s, "dth_b".into(), tx);
        poll(s, tx);
        assert!(s.shell.direct.thread_in_flight.is_some());
        view::close(s, tx);
        assert!(s.shell.direct.thread_in_flight.is_none());
        assert!(s.shell.direct.thread_error.is_none());
        s.shell.direct.list_in_flight = None;
    });

    let _ = release_a_tx.send(());
    drop(server);
}

#[test]
fn preferences_bind_preserves_other_backend_updates_and_agent_hint_respects_peer_health() {
    let mut rt = desktop_runtime((1100.0, 800.0));
    let backend_a = Backend::unauthenticated("http://127.0.0.1:9001/").unwrap();
    let backend_b = Backend::unauthenticated("http://127.0.0.1:9002/").unwrap();
    let backend_c = Backend::unauthenticated("http://127.0.0.1:9003/").unwrap();

    rt.update(|s, tx| {
        // 1. Preferences::bind from A -> C drops A's queued Direct updates while preserving B's.
        s.settings.shared.borrow_mut().bind(Some(backend_a.clone()));
        crate::settings::invalidate_direct_thread(s, &backend_a, "dth_a");
        crate::settings::invalidate_direct_thread(s, &backend_b, "dth_b");
        s.settings.shared.borrow_mut().bind(Some(backend_c.clone()));
        let a_updates = crate::settings::take_direct_updates(s, Some(&backend_a));
        assert!(
            !a_updates.full && a_updates.threads.is_empty(),
            "rebinding away from A must drop A's pending Direct updates"
        );
        let b_updates = crate::settings::take_direct_updates(s, Some(&backend_b));
        assert!(!b_updates.full);
        assert_eq!(b_updates.threads.len(), 1);
        assert!(b_updates.threads.contains("dth_b"));

        // 2. AgentHint(true) from a hidden tab does not invalidate Direct when another tab on the
        //    same backend is healthy, and does invalidate when no healthy stream exists.
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend_b.clone());
        }
        s.settings.shared.borrow_mut().bind(Some(backend_b.clone()));
        let _ = crate::settings::take_direct_updates(s, Some(&backend_b));
        crate::settings::connection_event_with_peer(
            s,
            &crate::transport::Event::AgentHint(true),
            true,
            true,
        );
        let suppressed = crate::settings::take_direct_updates(s, Some(&backend_b));
        assert!(
            !suppressed.full && suppressed.threads.is_empty(),
            "healthy same-backend peer must suppress full Direct invalidation on AgentHint(true)"
        );
        crate::settings::connection_event_with_peer(
            s,
            &crate::transport::Event::AgentHint(true),
            true,
            false,
        );
        let hint_update = crate::settings::take_direct_updates(s, Some(&backend_b));
        assert!(
            hint_update.full,
            "unhealthy backend must trigger full Direct invalidation on AgentHint(true)"
        );

        // 3. Targeted invalidation for the currently fetching thread keeps the in-flight read
        //    running and leaves thread_dirty queued for a trailing refresh.
        s.shell.direct.bound = Some(backend_b.clone());
        s.shell.direct.opened = true;
        s.shell.direct.view = View::Thread("dth_same".into());
        let (cancel_tx, cancel_rx) = codenomad_client::bounded::<()>(1);
        let (_out_tx, out_rx) = codenomad_client::bounded(1);
        let generation = s.shell.direct.generation;
        s.shell.direct.thread_in_flight = Some(super::InFlightThread {
            generation,
            thread_id: "dth_same".into(),
            rx: out_rx,
            _cancel: cancel_tx,
        });
        crate::settings::invalidate_direct_thread(s, &backend_b, "dth_same");
        poll(s, tx);
        assert!(
            !cancel_rx.is_closed(),
            "same-thread invalidation must not cancel the already in-flight read"
        );
        assert_eq!(
            s.shell.direct.thread_dirty.as_deref(),
            Some("dth_same"),
            "same-thread invalidation must queue a trailing refresh"
        );
        s.shell.direct.thread_in_flight = None;
        s.shell.direct.list_in_flight = None;
    });
}

#[test]
fn draft_reply_distinguishes_q1_retry_from_new_q2_reply_with_identical_text() {
    use super::submit_draft_reply;
    use codenomad_client::direct::{
        DeliveryState, DeliveryStatus, DirectMessage, Error, Sender, SourceRef,
    };
    use rune::edit::TextEdit;

    let mut rt = desktop_runtime((1100.0, 800.0));
    let sr1 = SourceRef {
        kind: "visa".into(),
        id: "Q1".into(),
        version: Some("v1".into()),
    };
    let sr2 = SourceRef {
        kind: "visa".into(),
        id: "Q2".into(),
        version: Some("v1".into()),
    };
    let q1 = agent_msg(
        "dth_q",
        "dmsg_q1",
        MessageKind::Question,
        "Confirm step 1?",
        vec![],
        Some(sr1.clone()),
    );
    let q2 = agent_msg(
        "dth_q",
        "dmsg_q2",
        MessageKind::Question,
        "Confirm step 2?",
        vec![],
        Some(sr2.clone()),
    );

    rt.update(|s, tx| {
        let backend = Backend::unauthenticated("http://127.0.0.1:1/").unwrap();
        s.shell.direct.bound = Some(backend.clone());
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend);
        }
        s.shell.direct.opened = true;
        s.shell.direct.view = View::Thread("dth_q".into());
        s.shell
            .direct
            .apply_thread(make_thread("dth_q", "Orion", 1, vec![q1.clone()]));
        s.shell
            .direct
            .drafts
            .insert("dth_q".into(), TextEdit::new("OK"));

        // 1. Send "OK" for Q1, simulate transport failure (Q1 NOT persisted on server).
        submit_draft_reply(s, tx);
        let req1 = s.shell.direct.test_reply_requests.last().unwrap().1.clone();
        assert_eq!(req1.in_reply_to.as_deref(), Some("dmsg_q1"));
        assert_eq!(req1.source_ref.as_ref(), Some(&sr1));
        let cid1 = req1.client_message_id.clone();

        let (err_tx, err_rx) = codenomad_client::bounded(1);
        err_tx.try_send(Err(Error::Unavailable)).unwrap();
        s.shell
            .direct
            .send_in_flight
            .get_mut("dth_q")
            .unwrap()
            .rx = err_rx;
        poll(s, tx);
        assert!(s.shell.direct.send_error.is_some());

        // 2. Genuine retry of Q1 with same text, target, and sourceRef reuses cid1.
        submit_draft_reply(s, tx);
        let req_retry = s.shell.direct.test_reply_requests.last().unwrap().1.clone();
        assert_eq!(req_retry.client_message_id, cid1);
        assert_eq!(req_retry.in_reply_to.as_deref(), Some("dmsg_q1"));
        assert_eq!(req_retry.source_ref.as_ref(), Some(&sr1));

        let (err_tx2, err_rx2) = codenomad_client::bounded(1);
        err_tx2.try_send(Err(Error::Unavailable)).unwrap();
        s.shell
            .direct
            .send_in_flight
            .get_mut("dth_q")
            .unwrap()
            .rx = err_rx2;
        poll(s, tx);

        // 3. Q1 was NOT recorded, then Q2 arrives: sending identical "OK" targets Q2 with a NEW cid.
        s.shell.direct.apply_thread(make_thread(
            "dth_q",
            "Orion",
            2,
            vec![q1.clone(), q2.clone()],
        ));
        submit_draft_reply(s, tx);
        let req_q2_unrecorded = s.shell.direct.test_reply_requests.last().unwrap().1.clone();
        assert_eq!(req_q2_unrecorded.in_reply_to.as_deref(), Some("dmsg_q2"));
        assert_eq!(req_q2_unrecorded.source_ref.as_ref(), Some(&sr2));
        assert_ne!(
            req_q2_unrecorded.client_message_id, cid1,
            "new reply to Q2 must not reuse Q1's failed clientMessageId when Q1 was not recorded"
        );
        let cid_q2 = req_q2_unrecorded.client_message_id.clone();

        // 4. Simulate transport failure AFTER the server already recorded Q2's reply, followed by
        //    a thread refresh containing that persisted reply and a new Q3.
        let (err_tx3, err_rx3) = codenomad_client::bounded(1);
        err_tx3.try_send(Err(Error::Unavailable)).unwrap();
        s.shell
            .direct
            .send_in_flight
            .get_mut("dth_q")
            .unwrap()
            .rx = err_rx3;
        poll(s, tx);
        assert!(s.shell.direct.pending_retry_client_id.contains_key("dth_q"));

        let persisted_q2_reply = DirectMessage {
            id: "dmsg_u2".into(),
            thread_id: "dth_q".into(),
            sender: Sender::User,
            kind: MessageKind::Reply,
            text: "OK".into(),
            files: vec![],
            choices: vec![],
            in_reply_to: Some("dmsg_q2".into()),
            choice_id: None,
            source_ref: Some(sr2.clone()),
            client_message_id: Some(cid_q2.clone()),
            device_id: None,
            created_at: 2_000,
            delivery: Some(DeliveryState {
                status: DeliveryStatus::Delivered,
                opencode_message_id: "msg_persisted_2".into(),
                delivered_at: Some(2_001),
                error: None,
                attempts: 1,
            }),
            form: None,
        };
        let q3 = agent_msg(
            "dth_q",
            "dmsg_q3",
            MessageKind::Question,
            "Confirm step 3?",
            vec![],
            Some(sr1.clone()),
        );
        s.shell.direct.apply_thread(make_thread(
            "dth_q",
            "Orion",
            1,
            vec![q1.clone(), q2.clone(), persisted_q2_reply.clone(), q3],
        ));
        assert!(
            !s.shell.direct.pending_retry_client_id.contains_key("dth_q"),
            "apply_thread must retire pending retry once its clientMessageId is persisted"
        );
        assert_eq!(
            s.shell
                .direct
                .drafts
                .get("dth_q")
                .map(|d| d.text.as_str()),
            Some(""),
            "apply_thread must clear the untouched matching draft once persisted"
        );
        assert!(
            s.shell.direct.send_error.is_none(),
            "apply_thread must clear stale send error once the reply is delivered"
        );

        s.shell
            .direct
            .drafts
            .insert("dth_q".into(), TextEdit::new("OK"));
        submit_draft_reply(s, tx);
        let req_q3 = s.shell.direct.test_reply_requests.last().unwrap().1.clone();
        assert_eq!(req_q3.in_reply_to.as_deref(), Some("dmsg_q3"));
        assert_ne!(
            req_q3.client_message_id, cid_q2,
            "replying after persisted Q2 reply must use a fresh clientMessageId"
        );

        // 5. Server 409 Conflict clears the conflicting clientMessageId and dispatches a refresh.
        s.shell.direct.thread_in_flight = None;
        let (conflict_tx, conflict_rx) = codenomad_client::bounded(1);
        conflict_tx.try_send(Err(Error::Conflict)).unwrap();
        s.shell
            .direct
            .send_in_flight
            .get_mut("dth_q")
            .unwrap()
            .rx = conflict_rx;
        poll(s, tx);
        assert!(!s.shell.direct.pending_retry_client_id.contains_key("dth_q"));
        assert_eq!(
            s.shell
                .direct
                .thread_in_flight
                .as_ref()
                .map(|f| f.thread_id.as_str()),
            Some("dth_q"),
            "409 Conflict must trigger a thread refresh on the same poll tick"
        );

        // 6. Free-form reply (no unanswered question, in_reply_to = None) also reconciles via
        //    apply_thread so a later identical free-form message gets a fresh clientMessageId.
        s.shell.direct.apply_thread(make_thread(
            "dth_q",
            "Orion",
            0,
            vec![agent_msg(
                "dth_q",
                "dmsg_info",
                MessageKind::Info,
                "Heads up",
                vec![],
                None,
            )],
        ));
        s.shell
            .direct
            .drafts
            .insert("dth_q".into(), TextEdit::new("OK"));
        submit_draft_reply(s, tx);
        let free1 = s.shell.direct.test_reply_requests.last().unwrap().1.clone();
        assert!(free1.in_reply_to.is_none());
        let (err_free_tx, err_free_rx) = codenomad_client::bounded(1);
        err_free_tx.try_send(Err(Error::Unavailable)).unwrap();
        s.shell
            .direct
            .send_in_flight
            .get_mut("dth_q")
            .unwrap()
            .rx = err_free_rx;
        poll(s, tx);
        s.shell.direct.apply_thread(make_thread(
            "dth_q",
            "Orion",
            0,
            vec![DirectMessage {
                client_message_id: Some(free1.client_message_id.clone()),
                in_reply_to: None,
                source_ref: None,
                ..persisted_q2_reply
            }],
        ));
        s.shell
            .direct
            .drafts
            .insert("dth_q".into(), TextEdit::new("OK"));
        submit_draft_reply(s, tx);
        let free2 = s.shell.direct.test_reply_requests.last().unwrap().1.clone();
        assert_ne!(
            free2.client_message_id, free1.client_message_id,
            "second identical free-form message after persisted first reply must use a fresh clientMessageId"
        );
        s.shell.direct.send_in_flight.clear();
        s.shell.direct.thread_in_flight = None;
        s.shell.direct.list_in_flight = None;

        // 7. A refreshed snapshot showing DeliveryStatus::Pending must NOT retire pending draft
        //    or choice retry IDs, whereas Failed retires the draft (inline Retry takes over) while
        //    keeping send_error and keeping pending_choice_client_id.
        let choice_q = agent_msg(
            "dth_p",
            "dmsg_cp1",
            MessageKind::Decision,
            "Approve?",
            vec![codenomad_client::direct::Choice {
                id: "approve".into(),
                label: "Approve".into(),
            }],
            Some(sr1.clone()),
        );
        s.shell.direct.view = View::Thread("dth_p".into());
        s.shell
            .direct
            .apply_thread(make_thread("dth_p", "Orion", 1, vec![choice_q.clone()]));
        s.shell
            .direct
            .drafts
            .insert("dth_p".into(), TextEdit::new("Yes"));
        submit_draft_reply(s, tx);
        let p_req = s.shell.direct.test_reply_requests.last().unwrap().1.clone();
        let p_cid = p_req.client_message_id.clone();
        let choice_key = ("dth_p".to_owned(), "dmsg_cp1".to_owned(), "approve".to_owned());
        s.shell
            .direct
            .pending_choice_client_id
            .insert(choice_key.clone(), "cid-choice-pending".into());

        // 7a. apply_thread arrives while send_in_flight is STILL active -> defers reconciliation
        //     until send settles, then reconciles on transport failure.
        let pending_msg = DirectMessage {
            id: "dmsg_up1".into(),
            thread_id: "dth_p".into(),
            sender: Sender::User,
            kind: MessageKind::Reply,
            text: "Yes".into(),
            files: vec![],
            choices: vec![],
            in_reply_to: Some("dmsg_cp1".into()),
            choice_id: None,
            source_ref: Some(sr1.clone()),
            client_message_id: Some(p_cid.clone()),
            device_id: None,
            created_at: 3_000,
            delivery: Some(DeliveryState {
                status: DeliveryStatus::Pending,
                opencode_message_id: "msg_pending_1".into(),
                delivered_at: None,
                error: None,
                attempts: 0,
            }),
            form: None,
        };
        let pending_choice_msg = DirectMessage {
            id: "dmsg_uc1".into(),
            client_message_id: Some("cid-choice-pending".into()),
            choice_id: Some("approve".into()),
            ..pending_msg.clone()
        };
        s.shell.direct.apply_thread(make_thread(
            "dth_p",
            "Orion",
            1,
            vec![
                choice_q.clone(),
                pending_msg.clone(),
                pending_choice_msg.clone(),
            ],
        ));
        assert!(s.shell.direct.pending_retry_client_id.contains_key("dth_p"));
        let (p_err_tx, p_err_rx) = codenomad_client::bounded(1);
        p_err_tx.try_send(Err(Error::Unavailable)).unwrap();
        s.shell
            .direct
            .send_in_flight
            .get_mut("dth_p")
            .unwrap()
            .rx = p_err_rx;
        poll(s, tx);
        // DeliveryStatus::Pending must preserve pending_retry_client_id, draft, send_error, and choice ID.
        assert!(
            s.shell.direct.pending_retry_client_id.contains_key("dth_p"),
            "Pending snapshot must preserve pending_retry_client_id for idempotent retry"
        );
        assert_eq!(
            s.shell.direct.drafts.get("dth_p").map(|d| d.text.as_str()),
            Some("Yes")
        );
        assert!(s.shell.direct.send_error.is_some());
        assert!(
            s.shell
                .direct
                .pending_choice_client_id
                .contains_key(&choice_key),
            "Pending choice snapshot must preserve pending_choice_client_id"
        );

        // 7b. Transitioning the persisted messages to Failed retires the draft retry ID (inline
        //     Retry button takes over) while preserving send_error and pending_choice_client_id.
        let mut failed_msg = pending_msg.clone();
        failed_msg.delivery.as_mut().unwrap().status = DeliveryStatus::Failed;
        let mut failed_choice_msg = pending_choice_msg.clone();
        failed_choice_msg.delivery.as_mut().unwrap().status = DeliveryStatus::Failed;
        s.shell.direct.apply_thread(make_thread(
            "dth_p",
            "Orion",
            1,
            vec![choice_q.clone(), failed_msg, failed_choice_msg],
        ));
        assert!(!s.shell.direct.pending_retry_client_id.contains_key("dth_p"));
        assert_eq!(
            s.shell.direct.drafts.get("dth_p").map(|d| d.text.as_str()),
            Some("")
        );
        assert!(
            s.shell.direct.send_error.is_some(),
            "Failed snapshot must keep send_error visible"
        );
        assert!(
            s.shell
                .direct
                .pending_choice_client_id
                .contains_key(&choice_key),
            "Failed choice snapshot must retain pending_choice_client_id for choice re-click retry"
        );

        // 7c. Once choice transitions to Delivered, pending_choice_client_id is retired.
        let mut delivered_choice_msg = pending_choice_msg;
        delivered_choice_msg.delivery.as_mut().unwrap().status = DeliveryStatus::Delivered;
        s.shell.direct.apply_thread(make_thread(
            "dth_p",
            "Orion",
            0,
            vec![choice_q, delivered_choice_msg],
        ));
        assert!(
            !s.shell
                .direct
                .pending_choice_client_id
                .contains_key(&choice_key),
            "Delivered choice snapshot must retire pending_choice_client_id"
        );

        s.shell.direct.send_in_flight.clear();
        s.shell.direct.thread_in_flight = None;
        s.shell.direct.list_in_flight = None;
    });
}

#[test]
fn a_reply_is_only_returned_to_a_trusted_connection_of_its_server() {
    use crate::files::test_http::Http;
    let trusted = Http::attested("installation", &[]);
    let untrusted = Http::attested("installation", &[]);
    crate::platform::block_on(untrusted.mismatch());
    let bound_to = |backend: &Backend| {
        let mut host = super::Host::default();
        host.reset_for_backend(Some(backend.clone()));
        let reply = rune::TextEdit::new("ab");
        host.drafts.insert("dth_a".into(), reply);
        host
    };

    let mut host = bound_to(&trusted.backend);
    host.reset_for_backend(Some(untrusted.backend.clone()));
    assert_eq!(host.kept_reply("dth_a"), None, "offered to it");
    host.reset_for_backend(Some(trusted.backend.clone()));
    assert_eq!(host.kept_reply("dth_a"), Some("ab"), "lost");

    let mut host = bound_to(&untrusted.backend);
    host.reset_for_backend(Some(trusted.backend.clone()));
    assert_eq!(host.kept_reply("dth_a"), Some("ab"), "lost with it");
}
