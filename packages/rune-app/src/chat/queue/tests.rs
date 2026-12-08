use super::*;
use crate::files::test_http::Http;
use codenomad_client::transport::Event;
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use serde_json::json;

fn queued(id: &str, delivery: Delivery, text: &str) -> QueuedPrompt {
    QueuedPrompt {
        id: id.into(),
        delivery,
        text: text.into(),
        parts: vec![],
        created: Some(1),
        editable: true,
    }
}

fn user_row(id: &str, text: &str) -> crate::history::Row {
    crate::history::decode_message(&json!({"id": id, "type": "user", "text": text}))
        .unwrap()
        .into()
}

fn runtime(s: State) -> Runtime<State> {
    let mut rt = Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (1000.0, 900.0),
        Env::new(false, 1.0),
    );
    settle(&mut rt);
    rt
}

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..16 {
        rt.frame(0.02);
    }
}

fn click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

#[test]
fn queued_actions_have_hover_and_keyboard_help() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = crate::init();
        s.phase = Phase::Streaming;
        s.transcript_display.queue.fixture_set(
            Some(http.backend.clone()),
            vec![queued("q1", Delivery::Queue, "Follow-up")],
        );
        let mut rt = runtime(s);
        let key = "queued-edit-q1";
        let button = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap();
        let label = "Edit queued prompt";
        assert_eq!(button.role, "button");
        assert_eq!(button.label.as_deref(), Some(label));

        let (x, y) = rt.find(key).unwrap();
        rt.pointer_move(x, y);
        rt.frame(1.0);
        rt.frame(1.0);
        assert_eq!(rt.help_tooltip().map(|(text, _)| text), Some(label));

        rt.pointer_leave();
        rt.update(|_, tx| tx.focus(key, true));
        rt.frame(0.02);
        assert_eq!(rt.help_tooltip().map(|(text, _)| text), Some(label));
    });
}

#[test]
fn narrow_queued_actions_dispatch_by_keyboard_and_disable_while_busy() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = crate::init();
        s.phase = Phase::Streaming;
        s.transcript_display.queue.fixture_set(
            Some(http.backend.clone()),
            vec![queued("q1", Delivery::Queue, "Follow-up")],
        );
        let mut rt = Runtime::new(
            s,
            |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
            (320.0, 914.0),
            Env::new(false, 1.0),
        );
        settle(&mut rt);
        let press = |rt: &mut Runtime<State>, key| {
            rt.key(KeyEvent {
                key,
                mods: Mods::default(),
            });
            settle(rt);
        };
        rt.update(|_, tx| tx.focus("queued-actions-q1:trigger", true));
        settle(&mut rt);
        press(&mut rt, Key::Enter);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.role == "menuitem" && e.label.as_deref() == Some("Copy"))
        );
        assert!(
            rt.elements().iter().any(|e| {
                e.role == "menuitem" && e.label.as_deref() == Some("Edit queued prompt")
            })
        );
        rt.set_viewport((1000.0, 914.0), 1.0);
        settle(&mut rt);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.role == "menuitem" && e.focused)
        );
        press(&mut rt, Key::Escape);
        assert!(
            rt.elements()
                .iter()
                .any(|e| { e.key.as_deref() == Some("queued-copy-q1") && e.focused })
        );
        rt.set_viewport((320.0, 914.0), 1.0);
        settle(&mut rt);
        assert!(
            rt.elements()
                .iter()
                .any(|e| { e.key.as_deref() == Some("queued-actions-q1:trigger") && e.focused })
        );
        press(&mut rt, Key::Enter);
        press(&mut rt, Key::Down);
        press(&mut rt, Key::Enter);
        rt.update_if(crate::chat::message_actions::poll);
        assert!(rt.state.transcript_display.queue.pending());
        let request = http.accept().await;
        assert_eq!(request.body, json!({"delivery": "steer"}));

        click(&mut rt, "queued-actions-q1:trigger");
        assert!(rt.elements().iter().any(|e| {
            e.role == "menuitem" && e.label.as_deref() == Some("Remove queued prompt")
        }));
        click(&mut rt, "queued-actions-q1:item:remove");
        rt.update_if(crate::chat::message_actions::poll);
        http.quiet().await;
        request.reply(200, json!({"ok": true})).await;
        wait_queue(&mut rt, "delivery settled", |s| {
            !s.transcript_display.queue.pending()
        })
        .await;
        assert_eq!(
            rt.state.transcript_display.queue.items()[0].delivery,
            Delivery::Steer
        );
    });
}

async fn wait_queue(rt: &mut Runtime<State>, name: &str, stop: impl Fn(&State) -> bool) {
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            rt.update_if(poll);
            rt.frame(0.02);
            if stop(&rt.state) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("missing {name}"));
}

async fn reply_empty_inbox(http: &Http) {
    let inbox = http.accept().await;
    assert!(
        inbox
            .header
            .starts_with("GET /workspaces/owned/instance/api/session/session/inbox ")
    );
    inbox.reply(200, json!({"data":[]})).await;
}

async fn reply_withdrawn(http: &Http, id: &str) {
    reply_empty_inbox(http).await;
    let history = http.accept().await;
    assert!(history.header.starts_with(&format!(
        "GET /workspaces/owned/instance/api/session/session/message/{id} "
    )));
    history
        .reply(
            404,
            json!({
                "_tag": "MessageNotFoundError", "sessionID": "session", "messageID": id,
                "message": "Message not found",
            }),
        )
        .await;
}

#[test]
fn queued_prompt_gestures_guard_double_submit_recover_from_errors_and_edit_draft() {
    platform::block_on(async {
        let http = Http::new().await;
        let (cmd_tx, cmd_rx) = bounded(16);
        let mut s = crate::init();
        s.phase = Phase::Streaming;
        s.commands = Some(cmd_tx);
        s.messages = vec![user_row("u1", "First prompt")];
        s.transcript_display.queue.fixture_set(
            Some(http.backend.clone()),
            vec![
                queued("q1", Delivery::Queue, "Queued follow-up"),
                queued("q2", Delivery::Queue, "Second queued"),
            ],
        );
        let mut rt = runtime(s);

        // Badge and controls render for queued items.
        assert!(rt.find("queued-badge-q1").is_some());
        assert!(rt.find("queued-copy-q1").is_some());
        assert!(rt.find("queued-delivery-q1").is_some());
        assert!(rt.find("queued-edit-q1").is_some());
        assert!(rt.find("queued-remove-q1").is_some());

        // Click "Steer now" -> holds busy; second click and keyboard Enter must NOT dispatch again.
        click(&mut rt, "queued-delivery-q1");
        wait_queue(&mut rt, "steer dispatch", |s| {
            s.transcript_display.queue.pending()
        })
        .await;
        let steer_req = http.accept().await;
        assert!(
            steer_req
                .header
                .starts_with("PATCH /workspaces/owned/instance/api/session/session/inbox/q1 ")
        );
        assert_eq!(steer_req.body, json!({"delivery": "steer"}));
        click(&mut rt, "queued-delivery-q1");
        click(&mut rt, "queued-remove-q2");
        http.quiet().await;

        steer_req.reply(200, json!({"ok": true})).await;
        wait_queue(&mut rt, "steer settled", |s| {
            !s.transcript_display.queue.pending()
                && s.transcript_display.queue.items()[0].delivery == Delivery::Steer
        })
        .await;
        assert!(
            matches!(cmd_rx.try_recv().ok(), Some(Command::SyncInbox(1))),
            "settled gesture advances publication fence and triggers authoritative inbox sync"
        );
        // An already-queued older authoritative snapshot (sync_epoch 0) must NOT undo the settled
        // delivery change; only a snapshot with sync_epoch >= 1 may apply.
        let (ev_tx, ev_rx) = bounded(4);
        rt.update(|s, _| s.incoming = Some(ev_rx));
        let rev = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(1));
        ev_tx
            .try_send(Event::Inbox {
                items: vec![
                    queued("q1", Delivery::Queue, "Queued follow-up"),
                    queued("q2", Delivery::Queue, "Second queued"),
                ],
                authoritative: true,
                fence: Some(
                    codenomad_client::inbox::InboxFence::from_revision(rev.clone(), 1)
                        .with_sync_epoch(0),
                ),
            })
            .unwrap();
        rt.update(|s, _| {
            let _ = crate::chat::events::poll_chat(s, 4);
        });
        assert_eq!(
            rt.state.transcript_display.queue.items()[0].delivery,
            Delivery::Steer,
            "older queued snapshot (sync_epoch 0) must not undo settled mutation"
        );
        ev_tx
            .try_send(Event::Inbox {
                items: vec![
                    queued("q1", Delivery::Steer, "Queued follow-up"),
                    queued("q2", Delivery::Queue, "Second queued"),
                ],
                authoritative: true,
                fence: Some(
                    codenomad_client::inbox::InboxFence::from_revision(rev, 1).with_sync_epoch(1),
                ),
            })
            .unwrap();
        rt.update(|s, _| {
            let _ = crate::chat::events::poll_chat(s, 4);
            s.incoming = None;
        });
        settle(&mut rt);
        assert!(
            rt.find("queued-badge-q1").is_none(),
            "steering item hides QUEUED badge while retaining Move to queue control"
        );

        // Keyboard Enter triggers "Move to queue" -> 500 error clears busy and shows alert.
        rt.update(|_, tx| tx.focus("queued-delivery-q1", true));
        settle(&mut rt);
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        settle(&mut rt);
        wait_queue(&mut rt, "demote dispatch", |s| {
            s.transcript_display.queue.pending()
        })
        .await;
        let demote_req = http.accept().await;
        assert_eq!(demote_req.body, json!({"delivery": "queue"}));
        demote_req.reply(500, json!({"error": "boom"})).await;
        wait_queue(&mut rt, "error settled", |s| {
            !s.transcript_display.queue.pending() && s.transcript_display.queue.has_error()
        })
        .await;
        assert!(matches!(
            cmd_rx.try_recv().ok(),
            Some(Command::SyncInbox(1))
        ));
        assert!(rt.elements().iter().any(|e| {
            e.role == "alert" && e.text.as_deref() == Some("Unable to update the prompt queue")
        }));

        // 501 surfaces localized unavailable message without locking buttons.
        click(&mut rt, "queued-remove-q2");
        wait_queue(&mut rt, "remove 501 dispatch", |s| {
            s.transcript_display.queue.pending()
        })
        .await;
        let unavail_req = http.accept().await;
        assert!(
            unavail_req
                .header
                .starts_with("DELETE /workspaces/owned/instance/api/session/session/inbox/q2 ")
        );
        unavail_req
            .reply(501, json!({"error": "unavailable"}))
            .await;
        wait_queue(&mut rt, "501 settled", |s| {
            !s.transcript_display.queue.pending()
                && s.transcript_display.queue.error
                    == Some("session.messageActions.serverUnavailable")
        })
        .await;
        let _ = cmd_rx.try_recv();
        assert!(rt.elements().iter().any(|e| {
            e.role == "alert"
                && e.text.as_deref() == Some("This server doesn’t support this action.")
        }));

        // A confirmed edit appends to the existing draft.
        rt.update(|s, _| s.draft.replace_text("Existing typing"));
        settle(&mut rt);
        click(&mut rt, "queued-edit-q1");
        wait_queue(&mut rt, "edit dispatch", |s| {
            s.transcript_display.queue.pending()
        })
        .await;
        let edit_req = http.accept().await;
        assert!(
            edit_req
                .header
                .starts_with("DELETE /workspaces/owned/instance/api/session/session/inbox/q1 ")
        );
        edit_req.reply(204, json!(null)).await;
        reply_withdrawn(&http, "q1").await;
        wait_queue(&mut rt, "edit settled", |s| {
            !s.transcript_display.queue.pending()
                && s.draft.text == "Existing typing\n\nQueued follow-up"
        })
        .await;
        assert!(
            !rt.state
                .transcript_display
                .queue
                .items()
                .iter()
                .any(|item| item.id == "q1"),
            "edited item leaves queue"
        );
        assert!(
            rt.state
                .transcript_display
                .queue
                .items()
                .iter()
                .any(|item| item.id == "q2")
        );
        http.quiet().await;
    });
}

#[test]
fn displaced_authoritative_sync_preserves_detached_anchor_and_deduplicates_pending_rows() {
    let (mut reader, lane) = crate::chat::reader::Reader::fixture_open();
    reader.install(false);
    let generation = reader.generation();
    let mut s = crate::init();
    s.phase = Phase::Streaming;
    s.reader = Some(reader);
    s.messages = (0..30)
        .map(|i| {
            user_row(
                &format!("row-{i:02}"),
                &format!("Message {i:02} body line.\n\n{}", "Detail ".repeat(18)),
            )
        })
        .collect();
    // Simulate an optimistic steer row temporarily present in both s.messages and queue.
    s.messages.push(user_row("q-move", "Promoted prompt"));
    s.transcript_display.queue.fixture_set(
        None,
        vec![queued("q-move", Delivery::Steer, "Promoted prompt")],
    );

    let mut rt = runtime(s);
    // Deduplication: q-move renders once, never twice.
    let q_count = rt
        .elements()
        .iter()
        .filter(|e| e.key.as_deref() == Some("q-move"))
        .count();
    assert_eq!(
        q_count, 1,
        "pending prompt must not duplicate committed row"
    );

    // Scroll to detached mid-history anchor row-12.
    rt.update(|_, tx| tx.scroll_key_to("row-12", -10.0));
    settle(&mut rt);
    let row_y = |rt: &Runtime<State>, key: &str| {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing {key}"))
            .rect[1]
    };
    let before_y = row_y(&rt, "row-12");

    // Authoritative ReaderSync delivers q-move ABOVE row-12 (displacing rows before the anchor).
    let mut reordered: Vec<crate::history::Row> = (0..30)
        .map(|i| {
            user_row(
                &format!("row-{i:02}"),
                &format!("Message {i:02} body line.\n\n{}", "Detail ".repeat(18)),
            )
        })
        .collect();
    reordered.insert(4, user_row("q-move", "Promoted prompt"));
    lane.events
        .try_send((
            generation,
            0,
            Event::ReaderSync {
                page: crate::history::Page {
                    rows: reordered,
                    older: None,
                    newer: None,
                    running: true,
                    user_file_references: false,
                },
                version: 1,
            },
        ))
        .unwrap();

    rt.update(|s, tx| {
        assert!(crate::chat::events::poll_chat(s, 8));
        let _ = crate::chat::reader::renderer_ready(s, tx);
    });
    settle(&mut rt);
    rt.update(|s, tx| {
        let _ = crate::chat::reader::renderer_ready(s, tx);
    });
    settle(&mut rt);

    assert!(
        !rt.state
            .transcript_display
            .queue
            .items()
            .iter()
            .any(|item| item.id == "q-move"),
        "committed row is pruned from pending queue"
    );
    assert_eq!(rt.state.messages[4].id, "q-move");
    let after_y = row_y(&rt, "row-12");
    assert!(
        (after_y - before_y).abs() < 0.5,
        "detached anchor jumped on displaced delivery: before={before_y}, after={after_y}"
    );

    // Detached historical window omits pending prompts from the tail.
    rt.update(|s, _| {
        s.history_detached = true;
        s.transcript_display
            .queue
            .fixture_set(None, vec![queued("q-tail", Delivery::Queue, "Tail only")]);
        s.revision += 1;
    });
    settle(&mut rt);
    assert!(rt.find("queued-badge-q-tail").is_none());

    // Pending-row reorder preserves a visible pending bookmark without jumping.
    let (ev_tx, ev_rx) = bounded(4);
    rt.update(|s, _| {
        s.history_detached = false;
        s.incoming = Some(ev_rx);
        s.transcript_display.queue.fixture_set(
            None,
            vec![
                queued("q-watch", Delivery::Queue, "Watched queued prompt"),
                queued(
                    "q-tail",
                    Delivery::Queue,
                    &format!("Tail prompt\n\n{}", "Long line ".repeat(40)),
                ),
            ],
        );
        s.revision += 1;
    });
    settle(&mut rt);
    rt.update(|_, tx| tx.scroll_key_to("q-watch", -24.0));
    settle(&mut rt);
    let before_pending_y = row_y(&rt, "q-watch");
    ev_tx
        .try_send(Event::Inbox {
            items: vec![
                queued(
                    "q-promoted",
                    Delivery::Steer,
                    &format!("Promoted above watched\n\n{}", "Detail ".repeat(30)),
                ),
                queued("q-watch", Delivery::Queue, "Watched queued prompt"),
                queued(
                    "q-tail",
                    Delivery::Queue,
                    &format!("Tail prompt\n\n{}", "Long line ".repeat(40)),
                ),
            ],
            authoritative: true,
            fence: None,
        })
        .unwrap();
    rt.update(|s, tx| {
        assert!(crate::chat::events::poll_chat(s, 4));
        let _ = crate::chat::reader::renderer_ready(s, tx);
    });
    settle(&mut rt);
    rt.update(|s, tx| {
        let _ = crate::chat::reader::renderer_ready(s, tx);
    });
    settle(&mut rt);
    let after_pending_y = row_y(&rt, "q-watch");
    assert!(
        (after_pending_y - before_pending_y).abs() < 0.5,
        "pending bookmark jumped on inbox reorder: before={before_pending_y}, after={after_pending_y}"
    );
}

#[test]
fn stale_scope_ignores_late_queued_prompt_completion() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = crate::init();
        s.phase = Phase::Streaming;
        s.messages = vec![user_row("u1", "First")];
        s.transcript_display.queue.fixture_set(
            Some(http.backend.clone()),
            vec![queued("q1", Delivery::Queue, "Old scope prompt")],
        );
        let mut rt = runtime(s);

        click(&mut rt, "queued-remove-q1");
        wait_queue(&mut rt, "remove dispatch", |s| {
            s.transcript_display.queue.pending()
        })
        .await;
        let req = http.accept().await;

        // Scope changes to another conversation before response arrives.
        rt.update(|s, _| {
            let mut other = http.backend.clone();
            other.session = "other-session".into();
            s.transcript_display.queue.bind(other);
        });
        req.reply(500, json!({"error": "late"})).await;
        wait_queue(&mut rt, "stale cleared", |s| {
            !s.transcript_display.queue.pending()
        })
        .await;
        assert!(
            !rt.state.transcript_display.queue.has_error(),
            "late error from expired conversation must not leak into current conversation"
        );
    });
}

#[test]
fn edit_preserves_prompt_when_withdrawal_response_is_lost() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = crate::init();
        s.phase = Phase::Streaming;
        s.transcript_display.queue.fixture_set(
            Some(http.backend.clone()),
            vec![queued("q1", Delivery::Queue, "Preserve me")],
        );
        let mut rt = runtime(s);

        click(&mut rt, "queued-edit-q1");
        let withdrawal = http.accept().await;
        assert!(withdrawal.header.starts_with("DELETE "));
        drop(withdrawal);
        reply_empty_inbox(&http).await;
        http.accept()
            .await
            .reply(404, json!({"error":"plain unmapped 404"}))
            .await;
        wait_queue(&mut rt, "lost withdrawal acknowledgement", |s| {
            !s.transcript_display.queue.pending()
        })
        .await;

        rt.update(|s, _| {
            assert!(receive_authoritative(s, Vec::new(), None));
        });
        settle(&mut rt);
        assert!(rt.state.transcript_display.queue.items().is_empty());
        assert!(rt.find("queued-edit-copy").is_none());
        assert!(rt.state.draft.text.is_empty());
        click(&mut rt, "queued-edit-restore");
        assert!(
            rt.state.draft.text.is_empty(),
            "rechecking alone cannot restore"
        );
        reply_withdrawn(&http, "q1").await;
        wait_queue(&mut rt, "exact history proof", |s| {
            !s.transcript_display.queue.pending()
        })
        .await;
        assert_eq!(rt.state.draft.text, "Preserve me");
    });
}

#[test]
fn a_withdrawal_acknowledgement_cannot_restore_a_queued_or_delivered_prompt() {
    platform::block_on(async {
        for still_queued in [true, false] {
            let http = Http::new().await;
            let mut s = crate::init();
            s.phase = Phase::Streaming;
            s.transcript_display.queue.fixture_set(
                Some(http.backend.clone()),
                vec![queued("q1", Delivery::Queue, "Follow-up")],
            );
            let mut rt = runtime(s);
            click(&mut rt, "queued-edit-q1");
            http.accept().await.reply(204, json!(null)).await;
            if still_queued {
                http.accept().await.reply(200, json!({"data":[
                    {"id":"q1","type":"user","delivery":"queue","payload":{"text":"Follow-up"}}
                ]})).await;
            } else {
                reply_empty_inbox(&http).await;
                let history = http.accept().await;
                assert!(
                    history.header.starts_with(
                        "GET /workspaces/owned/instance/api/session/session/message/q1 "
                    )
                );
                history
                    .reply(200, json!({"data":{"id":"q1","type":"user"}}))
                    .await;
            }
            wait_queue(&mut rt, "settled edit", |s| {
                !s.transcript_display.queue.pending()
            })
            .await;
            assert!(rt.state.draft.text.is_empty());
            assert_eq!(
                rt.state.transcript_display.queue.items().len(),
                usize::from(still_queued)
            );
            assert!(rt.find("queued-edit-restore").is_none());
        }
    });
}

#[test]
fn edit_preserves_prompt_in_recovery_slot_when_draft_changes_or_tab_suspends() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = crate::init();
        s.phase = Phase::Streaming;
        s.messages = vec![user_row("u1", "First")];
        let backend = &http.backend;
        s.transcript_display
            .bind(&backend.base, &backend.workspace, &backend.session);
        s.transcript_display.queue.fixture_set(
            Some(http.backend.clone()),
            vec![
                queued("q1", Delivery::Queue, "Preserve me"),
                queued("q2", Delivery::Queue, "Second queued"),
            ],
        );
        let mut rt = runtime(s);

        click(&mut rt, "queued-edit-q1");
        wait_queue(&mut rt, "edit delete dispatch", |s| {
            s.transcript_display.queue.pending()
        })
        .await;
        let req = http.accept().await;
        assert!(
            req.header
                .starts_with("DELETE /workspaces/owned/instance/api/session/session/inbox/q1 ")
        );

        // Tab suspends while DELETE is in flight even with an EMPTY draft -> must land in recovery slot.
        rt.update(|s, _| {
            s.renew_scope();
            s.transcript_display.queue.suspend();
        });
        req.reply(204, json!(null)).await;
        reply_withdrawn(&http, "q1").await;
        wait_queue(&mut rt, "suspended edit settled into recovery slot", |s| {
            !s.transcript_display.queue.pending()
        })
        .await;
        assert_eq!(
            rt.state.draft.text, "",
            "suspended edit must not silently hijack an empty draft"
        );
        assert_eq!(
            rt.state.transcript_display.queue.saved_edit(),
            Some("Preserve me"),
            "suspended edit must be preserved in recovery slot"
        );

        // Even once authoritative inbox re-enables actions and draft is empty, a second Edit is blocked while saved_edit is populated.
        let (ev_tx, ev_rx) = bounded(4);
        rt.update(|s, _| s.incoming = Some(ev_rx));
        let rev = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(1));
        ev_tx
            .try_send(Event::Inbox {
                items: vec![queued("q2", Delivery::Queue, "Second queued")],
                authoritative: true,
                fence: Some(
                    codenomad_client::inbox::InboxFence::from_revision(rev, 1).with_sync_epoch(1),
                ),
            })
            .unwrap();
        rt.update(|s, _| {
            assert!(crate::chat::events::poll_chat(s, 4));
        });
        settle(&mut rt);
        click(&mut rt, "queued-edit-q2");
        http.quiet().await;
        assert!(
            !rt.state.transcript_display.queue.pending(),
            "second Edit must be disabled while recovery slot holds a saved prompt"
        );

        // Explicit restore appends to the newer composer without discarding its attachments.
        let attachment = crate::composer::draft::Attachment::Agent("planner".into());
        rt.update(|s, _| {
            s.draft.replace_text("new draft");
            assert!(s.composer.draft.attach(attachment.clone()));
        });
        settle(&mut rt);
        assert!(rt.find("queued-edit-recovery").is_some());
        assert!(rt.find("queued-edit-copy").is_some());
        assert!(rt.find("queued-edit-discard").is_some());
        click(&mut rt, "queued-edit-restore");
        assert_eq!(rt.state.draft.text, "new draft\n\nPreserve me");
        assert_eq!(rt.state.composer.draft.attachments, vec![attachment]);
        assert_eq!(rt.state.transcript_display.queue.saved_edit(), None);

        // Text typed while the DELETE is in flight stays; the prompt waits in the recovery slot.
        settle(&mut rt);
        click(&mut rt, "queued-edit-q2");
        wait_queue(&mut rt, "second edit dispatch", |s| {
            s.transcript_display.queue.pending()
        })
        .await;
        let req = http.accept().await;
        assert!(req.header.starts_with("DELETE "));
        rt.update(|s, _| s.draft.replace_text("typed meanwhile"));
        req.reply(204, json!(null)).await;
        reply_withdrawn(&http, "q2").await;
        wait_queue(&mut rt, "edit settled after typing", |s| {
            !s.transcript_display.queue.pending()
        })
        .await;
        assert_eq!(rt.state.draft.text, "typed meanwhile");
        assert_eq!(
            rt.state.transcript_display.queue.saved_edit(),
            Some("Second queued")
        );

        rt.update(|s, _| {
            let mut other = backend.clone();
            other.session = "other-session".into();
            s.transcript_display
                .bind(&other.base, &other.workspace, &other.session);
            s.transcript_display.queue.bind(other);
            assert_eq!(s.transcript_display.queue.saved_edit(), None);
            s.transcript_display
                .bind(&backend.base, &backend.workspace, &backend.session);
            s.transcript_display.queue.bind(backend.clone());
            assert_eq!(
                s.transcript_display.queue.saved_edit(),
                Some("Second queued")
            );
        });

        let (events, incoming) = bounded(1);
        events.try_send(Event::HistoryInvalidated).unwrap();
        rt.update(|s, _| {
            s.incoming = Some(incoming);
            assert!(crate::chat::events::poll_chat(s, 4));
            assert_eq!(
                s.transcript_display.queue.saved_edit(),
                Some("Second queued")
            );
        });
    });
}

#[test]
fn non_editable_attachment_prompt_disables_edit_and_omits_download_and_committed_wins_overlap() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = crate::init();
        s.phase = Phase::Streaming;
        s.transcript_display.pictures.bind(http.backend.clone());
        s.messages = vec![
            user_row("m1", "Committed first"),
            user_row("m2", "Committed second"),
        ];
        let image_ref = crate::content::Reference {
            message: "q-att".into(),
            ordinal: 0,
            sha256: "a".repeat(64),
        };
        let attachment_item = QueuedPrompt {
            id: "q-att".into(),
            delivery: Delivery::Queue,
            text: "With file".into(),
            parts: vec![Part::File(crate::content::File {
                id: "f1".into(),
                reference: Some(image_ref.clone()),
                picture: Some(crate::content::PictureSource::Attachment(image_ref)),
                mime: "image/png".into(),
                name: Some("photo.png".into()),
            })],
            created: Some(2),
            editable: false,
        };
        let overlap_item = queued("m1", Delivery::Queue, "Stale pending copy");
        s.transcript_display.queue.fixture_set(
            Some(http.backend.clone()),
            vec![overlap_item, attachment_item.clone()],
        );
        let mut rt = runtime(s);

        // Deferred queued image renders as a metadata-only chip without an image view or HTTP fetch.
        assert!(rt.find("f1").is_some(), "metadata chip must render");
        assert!(
            rt.find("f1-image").is_none(),
            "deferred queued image must not mount an image view"
        );
        rt.update(|s, _| {
            let _ = s.transcript_display.pictures.poll(&s.reads, &s.wake);
        });
        http.quiet().await;

        // Committed row m1 takes precedence: no QUEUED badge or queue buttons for m1.
        assert!(rt.find("queued-badge-m1").is_none());
        assert!(rt.find("queued-delivery-m1").is_none());
        // Non-editable attachment prompt omits Edit and omits dead download button.
        assert!(
            rt.find("queued-edit-q-att").is_none(),
            "non-editable prompt must omit the Edit button instead of rendering it disabled"
        );
        assert!(
            rt.find("download-f1").is_none(),
            "queued deferred attachment must not render a dead download button"
        );

        // Event::InboxFailed marks cached queue rows inert and emits an assertive live-region announcement.
        let (ev_tx, ev_rx) = bounded(4);
        rt.update(|s, _| s.incoming = Some(ev_rx));
        ev_tx.try_send(Event::InboxFailed).unwrap();
        rt.update(|s, tx| {
            assert!(crate::chat::events::poll_chat(s, 4));
            assert!(crate::strings::with_locale("en", || poll(s, tx)));
        });
        settle(&mut rt);
        let a11y = rt.accessibility_json();
        let has_assertive_announcer =
            a11y["children"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|node| {
                    node["role"] == "status"
                        && node["name"] == "Unable to update the prompt queue"
                        && node["states"]
                            .as_array()
                            .is_some_and(|states| states.iter().any(|s| s == "live-assertive"))
                });
        assert!(
            has_assertive_announcer,
            "Event::InboxFailed must emit an assertive live-region announcement: {a11y}"
        );
        assert!(rt.state.transcript_display.queue.is_stale());
        assert!(rt.state.transcript_display.queue.has_error());

        // A non-authoritative targeted delta must NOT clear staleness or hide sibling cached rows.
        ev_tx
            .try_send(Event::InboxDelta(
                codenomad_client::inbox::InboxDelta::Removed("m1".into()),
            ))
            .unwrap();
        ev_tx
            .try_send(Event::Inbox {
                items: Vec::new(),
                authoritative: false,
                fence: None,
            })
            .unwrap();
        rt.update(|s, _| {
            let _ = crate::chat::events::poll_chat(s, 4);
        });
        settle(&mut rt);
        assert!(
            rt.state.transcript_display.queue.is_stale(),
            "non-authoritative SSE delta must not clear inbox staleness"
        );
        assert_eq!(
            rt.state
                .transcript_display
                .queue
                .items()
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            vec!["q-att"],
            "removing one ID or sending non-authoritative Event::Inbox must preserve still-queued q-att"
        );
        click(&mut rt, "queued-delivery-q-att");
        assert!(
            !rt.state.transcript_display.queue.pending(),
            "cached queue actions must remain inert until authoritative GET settles"
        );

        // An authoritative Event::Inbox whose fence was invalidated while queued must also be rejected.
        let inbox_rev = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(2));
        ev_tx
            .try_send(Event::Inbox {
                items: Vec::new(),
                authoritative: true,
                fence: Some(codenomad_client::inbox::InboxFence::from_revision(
                    inbox_rev.clone(),
                    1,
                )),
            })
            .unwrap();
        rt.update(|s, _| {
            let _ = crate::chat::events::poll_chat(s, 4);
        });
        settle(&mut rt);
        assert!(
            rt.state.transcript_display.queue.is_stale(),
            "queued authoritative snapshot invalidated by wire revision must be rejected"
        );
        assert!(
            !rt.state.transcript_display.queue.items().is_empty(),
            "rejected invalidated snapshot must not mutate cached queue"
        );

        // Authoritative empty Event::Inbox with current fence clears cached rows and stale error.
        ev_tx
            .try_send(Event::Inbox {
                items: Vec::new(),
                authoritative: true,
                fence: Some(codenomad_client::inbox::InboxFence::from_revision(
                    inbox_rev, 2,
                )),
            })
            .unwrap();
        rt.update(|s, _| {
            assert!(crate::chat::events::poll_chat(s, 4));
        });
        settle(&mut rt);
        assert!(!rt.state.transcript_display.queue.is_stale());
        assert!(rt.state.transcript_display.queue.items().is_empty());
        assert!(rt.find("queued-badge-q-att").is_none());
    });
}

#[test]
fn empty_inbox_before_resuming_history_page_preserves_committed_queued_bookmark() {
    let (mut reader, _lane) = crate::chat::reader::Reader::fixture_open();
    reader.install(false);
    let mut s = crate::init();
    s.phase = Phase::Streaming;
    s.reader = Some(reader);
    s.messages = (0..18)
        .map(|i| {
            user_row(
                &format!("row-{i:02}"),
                &format!("Message {i:02}\n\n{}", "Body ".repeat(14)),
            )
        })
        .collect();
    s.transcript_display.queue.fixture_set(
        None,
        vec![
            queued("q-commit", Delivery::Queue, "Bookmarked queued prompt"),
            queued(
                "q-tail",
                Delivery::Queue,
                &format!("Tail prompt\n\n{}", "Long line\n\n".repeat(60)),
            ),
        ],
    );
    let mut rt = runtime(s);
    rt.update(|_, tx| tx.scroll_key_to("q-commit", -20.0));
    settle(&mut rt);

    // Suspend while viewing q-commit, then resume (resume_pending == true).
    let (ev_tx, ev_rx) = bounded(4);
    rt.update(|s, tx| {
        crate::chat::reader::suspend(s);
        s.transcript_display.queue.suspend();
        s.incoming = Some(ev_rx);
        crate::chat::reader::resume(s, tx);
    });
    assert!(matches!(
        rt.state.reader.as_ref().unwrap().bookmark(),
        crate::chat::reading::Bookmark::Message { id, .. } if id == "q-commit"
    ));

    // Empty authoritative inbox arrives BEFORE the resuming history page (q-commit committed while
    // suspended): must NOT erase the saved bookmark while resume_pending is still true.
    ev_tx
        .try_send(Event::Inbox {
            items: Vec::new(),
            authoritative: true,
            fence: None,
        })
        .unwrap();
    rt.update(|s, _| {
        assert!(crate::chat::events::poll_chat(s, 4));
    });
    assert!(
        matches!(
            rt.state.reader.as_ref().unwrap().bookmark(),
            crate::chat::reading::Bookmark::Message { id, .. } if id == "q-commit"
        ),
        "empty inbox arriving before resuming history must not erase bookmark"
    );

    // Resuming history page now arrives containing committed q-commit -> bookmark survives!
    let mut committed_rows = rt.state.messages.clone();
    committed_rows.push(user_row("q-commit", "Bookmarked queued prompt"));
    let page = crate::history::Page {
        rows: committed_rows,
        older: None,
        newer: None,
        running: false,
        user_file_references: false,
    };
    rt.update(|s, _| {
        assert!(!crate::chat::reader::reconcile_bookmark(s, &page));
    });
    assert!(
        matches!(
            rt.state.reader.as_ref().unwrap().bookmark(),
            crate::chat::reading::Bookmark::Message { id, .. } if id == "q-commit"
        ),
        "resuming history page containing committed q-commit must retain saved bookmark"
    );
}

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
        draft_at_start: Default::default(),
        edit: None,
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

#[test]
fn queued_copy_works_inline_and_in_overflow_with_transient_feedback_without_mutating() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = crate::init();
        s.phase = Phase::Streaming;
        s.transcript_display.queue.fixture_set(
            Some(http.backend.clone()),
            vec![
                queued("q1", Delivery::Queue, "Copy this follow-up"),
                queued("q2", Delivery::Steer, "   "),
            ],
        );
        let mut rt = runtime(s);
        let clipboard = rune::clipboard::memory();
        rt.use_clipboard(&clipboard);

        // Inline order matches Legacy UI: Copy, Steer now, Edit, Remove.
        let copy_x = rt.find("queued-copy-q1").expect("queued-copy-q1").0;
        let delivery_x = rt.find("queued-delivery-q1").expect("queued-delivery-q1").0;
        let edit_x = rt.find("queued-edit-q1").expect("queued-edit-q1").0;
        let remove_x = rt.find("queued-remove-q1").expect("queued-remove-q1").0;
        assert!(copy_x < delivery_x && delivery_x < edit_x && edit_x < remove_x);

        // Whitespace-only queued prompt omits Copy while keeping queue controls.
        assert!(rt.find("queued-copy-q2").is_none());
        assert!(rt.find("queued-delivery-q2").is_some());

        let button_label = |rt: &Runtime<State>, key: &str| {
            rt.elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some(key))
                .and_then(|e| e.label)
        };
        assert_eq!(button_label(&rt, "queued-copy-q1").as_deref(), Some("Copy"));

        // Clicking inline Copy copies the queued text without mutating or removing the row.
        click(&mut rt, "queued-copy-q1");
        assert_eq!(
            clipboard.text().as_deref().map(String::as_str),
            Some("Copy this follow-up")
        );
        assert_eq!(
            button_label(&rt, "queued-copy-q1").as_deref(),
            Some("Copied!")
        );
        assert_eq!(rt.state.transcript_display.queue.items().len(), 2);
        assert_eq!(
            rt.state.transcript_display.queue.items()[0].text,
            "Copy this follow-up"
        );
        assert!(!rt.state.transcript_display.queue.pending());
        http.quiet().await;

        // Transient "Copied!" label reverts to "Copy" after the 2s feedback window.
        rt.frame(COPY_FEEDBACK_SECONDS + 0.1);
        rt.update_if(poll);
        rt.frame(0.02);
        assert_eq!(button_label(&rt, "queued-copy-q1").as_deref(), Some("Copy"));

        // Narrow overflow menu exposes Copy first and keeps it usable even while queue is stale.
        rt.set_viewport((320.0, 914.0), 1.0);
        settle(&mut rt);
        assert!(rt.find("queued-copy-q1").is_none());
        rt.update(|s, _| s.transcript_display.queue.failed());
        settle(&mut rt);

        click(&mut rt, "queued-actions-q1:trigger");
        let menu_labels: Vec<String> = rt
            .elements()
            .into_iter()
            .filter(|e| e.role == "menuitem")
            .filter_map(|e| e.label)
            .collect();
        assert_eq!(
            menu_labels,
            vec![
                "Copy",
                "Steer now",
                "Edit queued prompt",
                "Remove queued prompt",
            ]
        );

        let fresh_clipboard = rune::clipboard::memory();
        rt.use_clipboard(&fresh_clipboard);
        click(&mut rt, "queued-actions-q1:item:copy");
        rt.update_if(crate::chat::message_actions::poll);
        assert_eq!(
            fresh_clipboard.text().as_deref().map(String::as_str),
            Some("Copy this follow-up")
        );
        assert_eq!(rt.state.transcript_display.queue.items().len(), 2);
        http.quiet().await;

        // Re-opening the overflow menu within 2s shows "Copied!", then reverts after timeout.
        click(&mut rt, "queued-actions-q1:trigger");
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.role == "menuitem" && e.label.as_deref() == Some("Copied!"))
        );
        rt.frame(COPY_FEEDBACK_SECONDS + 0.1);
        rt.update_if(poll);
        rt.frame(0.02);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.role == "menuitem" && e.label.as_deref() == Some("Copy"))
        );
    });
}

#[test]
fn queued_actions_focus_ownership_and_keyboard_navigation_across_all_four_actions() {
    assert_eq!(focused_action_owner("queued-copy-q1"), Some("q1"));
    assert_eq!(focused_action_owner("queued-delivery-q1"), Some("q1"));
    assert_eq!(focused_action_owner("queued-edit-q1"), Some("q1"));
    assert_eq!(focused_action_owner("queued-remove-q1"), Some("q1"));
    assert_eq!(
        focused_action_owner("queued-actions-q1:trigger"),
        Some("q1")
    );
    assert_eq!(focused_action_owner("copy-message-q1"), None);

    platform::block_on(async {
        let http = Http::new().await;
        let mut s = crate::init();
        s.phase = Phase::Streaming;
        s.transcript_display.queue.fixture_set(
            Some(http.backend.clone()),
            vec![queued("q1", Delivery::Queue, "Keyboard follow-up")],
        );
        let mut rt = runtime(s);
        let clipboard = rune::clipboard::memory();
        rt.use_clipboard(&clipboard);

        let press = |rt: &mut Runtime<State>, key| {
            rt.key(KeyEvent {
                key,
                mods: Mods::default(),
            });
            rt.update(|s, tx| {
                let _ = crate::transcript_state::Display::poll(s, false, tx.clock(), tx);
            });
            settle(rt);
        };
        let focused_key = |rt: &Runtime<State>| {
            rt.elements()
                .into_iter()
                .find(|e| e.focused)
                .and_then(|e| e.key)
        };

        // Focusing queued-copy-q1 reveals the header actions without hover and Enter copies text.
        rt.update(|_, tx| tx.focus("queued-copy-q1", true));
        rt.update(|s, tx| {
            let _ = crate::transcript_state::Display::poll(s, false, tx.clock(), tx);
        });
        settle(&mut rt);
        let elements = rt.elements();
        let copy_el = elements
            .iter()
            .find(|e| e.key.as_deref() == Some("queued-copy-q1"))
            .expect("queued-copy-q1 element");
        let parent_path = copy_el.path.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
        let actions_opacity = elements
            .iter()
            .find(|e| e.path == parent_path)
            .expect("queued actions wrapper")
            .opacity;
        assert_eq!(actions_opacity, 1.0, "focused queued Copy reveals actions");

        press(&mut rt, Key::Enter);
        assert_eq!(
            clipboard.text().as_deref().map(String::as_str),
            Some("Keyboard follow-up")
        );
        assert_eq!(rt.state.transcript_display.queue.items().len(), 1);
        http.quiet().await;

        // Tab walks cleanly across all four inline queued actions.
        assert_eq!(focused_key(&rt).as_deref(), Some("queued-copy-q1"));
        press(&mut rt, Key::Tab);
        assert_eq!(focused_key(&rt).as_deref(), Some("queued-delivery-q1"));
        press(&mut rt, Key::Tab);
        assert_eq!(focused_key(&rt).as_deref(), Some("queued-edit-q1"));
        press(&mut rt, Key::Tab);
        assert_eq!(focused_key(&rt).as_deref(), Some("queued-remove-q1"));

        // Resizing narrow from queued-copy-q1 preserves focus on the overflow trigger.
        rt.update(|_, tx| tx.focus("queued-copy-q1", true));
        settle(&mut rt);
        rt.set_viewport((320.0, 914.0), 1.0);
        settle(&mut rt);
        assert_eq!(
            focused_key(&rt).as_deref(),
            Some("queued-actions-q1:trigger")
        );

        // Opening the overflow menu navigates all four actions by ArrowDown.
        press(&mut rt, Key::Enter);
        let focused_menu_label = |rt: &Runtime<State>| {
            rt.elements()
                .into_iter()
                .find(|e| e.role == "menuitem" && e.focused)
                .and_then(|e| e.label)
        };
        assert_eq!(focused_menu_label(&rt).as_deref(), Some("Copied!"));
        press(&mut rt, Key::Down);
        assert_eq!(focused_menu_label(&rt).as_deref(), Some("Steer now"));
        press(&mut rt, Key::Down);
        assert_eq!(
            focused_menu_label(&rt).as_deref(),
            Some("Edit queued prompt")
        );
        press(&mut rt, Key::Down);
        assert_eq!(
            focused_menu_label(&rt).as_deref(),
            Some("Remove queued prompt")
        );

        // Closing the menu and widening restores focus to queued-copy-q1.
        press(&mut rt, Key::Escape);
        assert_eq!(
            focused_key(&rt).as_deref(),
            Some("queued-actions-q1:trigger")
        );
        rt.set_viewport((1000.0, 914.0), 1.0);
        settle(&mut rt);
        assert_eq!(focused_key(&rt).as_deref(), Some("queued-copy-q1"));
    });
}
