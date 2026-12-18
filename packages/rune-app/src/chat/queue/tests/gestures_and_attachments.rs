use super::*;
use crate::{Phase, content::Part, files::test_http::Http, transport::Command};
use codenomad_client::transport::Event;
use rune::{Key, KeyEvent, Mods};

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
        assert!(
            rt.find("steer-badge-q1").is_some(),
            "steering item shows Steering status badge"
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

        // Edit works even when composer already has a draft and replaces it on 204.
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
        wait_queue(&mut rt, "edit settled", |s| {
            !s.transcript_display.queue.pending() && s.draft.text == "Queued follow-up"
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
