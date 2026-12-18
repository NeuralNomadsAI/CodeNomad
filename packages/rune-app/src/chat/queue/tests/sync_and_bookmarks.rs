use super::*;
use crate::Phase;
use codenomad_client::transport::Event;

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
