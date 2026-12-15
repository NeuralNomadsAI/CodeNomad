use super::Reading;
use crate::history::{Page, Row};

fn row(id: &str) -> Row {
    crate::history::decode_message(&serde_json::json!({"id": id, "type": "user", "text": id}))
        .unwrap()
        .into()
}

#[test]
fn a_filter_reply_needs_known_edges_and_a_measured_passage_before_reuse() {
    let resident = [row("before"), row("hit"), row("after")];
    let reading = Reading::default();
    let bounds = [0., 0., 500., 300.];
    for leading in [false, true] {
        let mut page = Page {
            rows: if leading {
                resident[1..].to_vec()
            } else {
                resident[..2].to_vec()
            },
            older: leading.then(|| "older".into()),
            newer: (!leading).then(|| "newer".into()),
            running: false,
            user_file_references: false,
        };
        assert!(reading.trims_passage("hit", &resident, &page, bounds));
        let (_alive, rect) = reading.live_row_handle("hit");
        rect.set([0., 100., 500., 100.]);
        assert!(!reading.trims_passage("hit", &resident, &page, bounds));
        if leading {
            page.rows.insert(0, row("revealed"));
        } else {
            page.rows.push(row("revealed"));
        }
        assert!(reading.trims_passage("hit", &resident, &page, bounds));
        page.older = None;
        page.newer = None;
        assert!(!reading.trims_passage("hit", &resident, &page, bounds));
    }
}

#[test]
fn local_first_at_offset_zero_keeps_top_authority_without_waiting_for_scroll_commit() {
    use super::{Bookmark, ScrollObserved};
    use crate::chat::reader::{self, Reader, Reconcile};

    let mut s = crate::init();
    s.show_chat();
    s.phase = crate::Phase::Ready;
    s.can_older = false;
    s.messages = vec![row("first"), row("middle"), row("last")];
    s.tool_diff_preferences
        .history_bounds
        .set([0.0, 100.0, 500.0, 300.0]);
    let (mut reader, _lane) = Reader::open();
    reader.install(false);
    reader.resume_watching(
        Bookmark::Message {
            id: "last".into(),
            offset: 0.0,
        },
        s.transcript_display.reading(),
    );
    s.reader = Some(reader);

    let (_alive_first, first_rect) = s.transcript_display.reading().live_row_handle("first");
    first_rect.set([0.0, 100.0, 500.0, 120.0]);
    let (_alive_last, last_rect) = s.transcript_display.reading().live_row_handle("last");
    last_rect.set([0.0, 700.0, 500.0, 120.0]);

    // Positive witness: viewport is already settled at offset 0.0, so scroll_to_instant(0, 0)
    // emits no offset callback. First must claim top ownership immediately without leaving
    // pending_scroll_commit or ignore_manual_once stuck.
    s.transcript_display
        .reading()
        .scroll_state
        .set(ScrollObserved {
            offset: 0.0,
            prev_offset: 0.0,
            max: 600.0,
            viewport_w: 500.0,
            viewport_h: 300.0,
            seq: 2,
            ..ScrollObserved::default()
        });
    let mut tx = rune::Tx::default();
    assert!(reader::oldest(&mut s, &mut tx));
    assert!(!s.transcript_display.reading().pending_scroll_commit());
    assert!(
        !s.transcript_display
            .reading()
            .scroll_state
            .get()
            .ignore_manual_once
    );

    let page = Page {
        rows: s.messages.clone(),
        older: None,
        newer: None,
        running: false,
        user_file_references: false,
    };
    assert!(matches!(
        reader::reconcile_bookmark_for_sync(&mut s, &page),
        Reconcile::Keep
    ));
    assert_eq!(
        s.reader.as_ref().unwrap().bookmark(),
        &Bookmark::Message {
            id: "first".into(),
            offset: 0.0,
        }
    );

    // Counter-proof: when scrolled away from top, First still marks pending_scroll_commit
    // and ignore_manual_once so stale live_rows are not adopted before the scroll commits.
    let mut moved = s.transcript_display.reading().scroll_state.get();
    moved.offset = 240.0;
    s.transcript_display.reading().scroll_state.set(moved);
    s.reader.as_mut().unwrap().resume_watching(
        Bookmark::Message {
            id: "last".into(),
            offset: 0.0,
        },
        s.transcript_display.reading(),
    );
    assert!(reader::oldest(&mut s, &mut tx));
    assert!(s.transcript_display.reading().pending_scroll_commit());
    assert!(
        s.transcript_display
            .reading()
            .scroll_state
            .get()
            .ignore_manual_once
    );
    assert!(matches!(
        reader::reconcile_bookmark_for_sync(&mut s, &page),
        Reconcile::Keep
    ));
    assert!(s.reader.as_ref().unwrap().awaiting_manual_probe());
    assert_eq!(
        s.reader.as_ref().unwrap().bookmark(),
        &Bookmark::Message {
            id: "last".into(),
            offset: 0.0,
        }
    );
}

#[test]
fn filter_change_during_resuming_oldest_keeps_oldest_without_refetching() {
    use super::Bookmark;
    use crate::chat::reader::{self, Reader, Reconcile};
    use codenomad_client::recovery::demand::Target;

    let mut s = crate::init();
    s.show_chat();
    s.phase = crate::Phase::Ready;
    s.can_older = true;
    s.messages = vec![row("old"), row("cur")];
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    s.transcript_display.messages.seed_backend(backend);
    let (mut reader, lane) = Reader::open();
    reader.install(false);
    reader.resume_watching(Bookmark::Latest, s.transcript_display.reading());
    s.reader = Some(reader);

    let mut tx = rune::Tx::default();
    assert!(reader::oldest(&mut s, &mut tx));
    assert_eq!(lane.demand.current().target, Some(Target::Oldest));

    reader::refresh_for_filter_change(&mut s);
    assert_eq!(lane.demand.current().target, Some(Target::Oldest));

    let oldest_page = Page {
        rows: vec![row("oldest-0"), row("oldest-1")],
        older: None,
        newer: Some("newer".into()),
        running: false,
        user_file_references: false,
    };
    assert!(matches!(
        reader::reconcile_bookmark_for_sync(&mut s, &oldest_page),
        Reconcile::Keep
    ));
    assert_eq!(
        s.reader.as_ref().unwrap().bookmark(),
        &Bookmark::Message {
            id: "oldest-0".into(),
            offset: 0.0,
        }
    );
}

#[test]
fn cancel_jump_preserves_centered_search_position_until_manual_scroll() {
    use super::Bookmark;
    use crate::{
        chat::{
            reader::{self, Reader},
            search_hit::SearchHit,
        },
        timeline::Timeline,
    };
    use codenomad_client::search::{Hit, Kind};

    let mut s = crate::init();
    s.show_chat();
    s.phase = crate::Phase::Ready;
    s.messages = vec![row("row-0")];
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    s.transcript_display.messages.seed_backend(backend);
    s.tool_diff_preferences
        .history_bounds
        .set([0.0, 100.0, 500.0, 300.0]);
    let (_alive, rect) = s.transcript_display.reading().live_row_handle("row-0");
    rect.set([0.0, -140.0, 500.0, 800.0]);
    let (mut reader, _lane) = Reader::open();
    reader.install(false);
    s.reader = Some(reader);

    let hit = SearchHit::new(
        &Hit {
            session: "s".into(),
            message: "row-0".into(),
            role: "user".into(),
            part: 0,
            kind: Kind::Text,
            excerpt: "row-0".into(),
        },
        "row-0",
        false,
    );
    let hit_id = hit.id;
    s.transcript_display.search_highlight = Some(hit);

    let mut tx = rune::Tx::default();
    Timeline::fixture_seek_message(&mut s, "row-0", &mut tx);
    reader::refresh_for_filter_change(&mut s);
    assert!(s.transcript_display.timeline.resuming_search(hit_id));
    assert_eq!(
        s.reader.as_ref().unwrap().bookmark(),
        &Bookmark::Message {
            id: "row-0".into(),
            offset: 0.0,
        }
    );

    // Positive witness: cancelling the jump before ReaderSync (e.g., reconnect or outline
    // invalidation) without a manual scroll preserves the live centered row offset.
    crate::timeline::cancel_jump(&mut s);
    assert!(!s.transcript_display.timeline.resuming_search(hit_id));
    assert_eq!(
        s.reader.as_ref().unwrap().bookmark(),
        &Bookmark::Message {
            id: "row-0".into(),
            offset: -240.0,
        }
    );

    // Counter-proof: after a manual scroll during the pending filter resume, cancel_jump
    // must not overwrite the bookmark with the old centered row offset.
    s.reader.as_mut().unwrap().install(false);
    Timeline::fixture_seek_message(&mut s, "row-0", &mut tx);
    reader::refresh_for_filter_change(&mut s);
    assert!(s.transcript_display.timeline.resuming_search(hit_id));
    s.transcript_display.reading().bump_manual_scroll();
    crate::timeline::cancel_jump(&mut s);
    assert_eq!(
        s.reader.as_ref().unwrap().bookmark(),
        &Bookmark::Message {
            id: "row-0".into(),
            offset: 0.0,
        }
    );
}

#[test]
fn manual_scroll_clears_restored_resize_anchor_without_eviction_rescue() {
    use super::Bookmark;

    let mut reading = Reading::default();
    reading.apply_restored(
        &Bookmark::Message {
            id: "long-a".into(),
            offset: -120.0,
        },
        2,
        true,
    );
    assert!(reading.resize_anchor.is_some());
    assert_eq!(
        reading.bookmark(false),
        Bookmark::Message {
            id: "long-a".into(),
            offset: -120.0,
        }
    );

    // Manual scroll after apply_restored (where resize_anchor.observed is None) must expire
    // resize_anchor instead of mistaking a later row at the probe for a width-growth eviction.
    reading.bump_manual_scroll();
    assert_eq!(
        reading.record_for_revision(
            2,
            "row-after",
            100.0,
            [0.0, 95.0, 500.0, 50.0],
            |anchor, id| anchor == "long-a" && id == "row-after",
        ),
        None
    );
    assert!(reading.resize_anchor.is_none());
    assert_eq!(
        reading.bookmark(false),
        Bookmark::Message {
            id: "row-after".into(),
            offset: -5.0,
        }
    );

    // Same guarantee for rescue_target_if_evicted.
    reading.apply_restored(
        &Bookmark::Message {
            id: "long-a".into(),
            offset: -120.0,
        },
        3,
        true,
    );
    let (_alive, rect) = reading.live_row_handle("row-after");
    rect.set([0.0, 100.0, 500.0, 50.0]);
    let rows = [row("long-a"), row("row-after")];
    reading.bump_manual_scroll();
    assert_eq!(
        reading.rescue_target_if_evicted(&rows, [0.0, 100.0, 500.0, 300.0]),
        None
    );
    assert!(reading.resize_anchor.is_none());
}

#[test]
fn session_switch_a_b_a_drops_lookup_and_clears_stale_jump_and_resize_anchor() {
    use super::{Bookmark, Jump};

    let mut s = crate::init();
    s.transcript_display.bind("server", "workspace", "ses-a");
    let (send, recv) = codenomad_client::bounded(1);
    {
        let reading = s.transcript_display.reading_mut();
        reading.arm_deferred_passage(("row-a".into(), -24.0));
        reading.set_jump("u-old".into());
        reading.apply_restored(
            &Bookmark::Message {
                id: "anchor-a".into(),
                offset: -80.0,
            },
            4,
            true,
        );
        reading.lookup = Some(Jump {
            scope: s.input_scope.clone(),
            position: Some("u-old".into()),
            manual_seq: reading.manual_scroll_seq(),
            steps: vec![true],
            result: recv,
        });
    }

    // Leaving A for B must immediately cancel A's in-flight outline lookup.
    s.transcript_display.bind("server", "workspace", "ses-b");
    assert!(
        send.is_closed(),
        "leaving session A must cancel its in-flight outline lookup immediately"
    );

    // Returning from B to A must not revive stale deferred reflow, jump target, lookup, or resize anchor.
    s.transcript_display.bind("server", "workspace", "ses-a");
    let reading = s.transcript_display.reading();
    assert!(reading.deferred_passage.is_none());
    assert!(reading.jump_target().is_none());
    assert!(reading.lookup.is_none());
    assert!(reading.resize_anchor.is_none());
}

#[test]
fn bottom_clamped_user_jump_blocks_only_while_in_flight_and_keeps_cursor_for_chaining() {
    use super::{Jump, Passage, jump_user, keep_passage};
    use crate::chat::reader::{self, Reader};

    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    s.messages = vec![row("u1"), row("u2"), row("u3")];
    let (mut reader, _lane) = Reader::open();
    reader.install(false);
    s.reader = Some(reader);
    let mut tx = rune::Tx::default();

    // Resident jump_user starts in flight and blocks keep_passage and preserve_anchor_in_place.
    assert!(jump_user(&mut s, true, &mut tx));
    assert_eq!(s.transcript_display.reading().active_jump(), Some("u3"));
    assert!(s.transcript_display.reading().has_pending_user_jump());
    {
        let reading = s.transcript_display.reading_mut();
        reading.passage = Some(Passage {
            message: "u3".into(),
            key: "fragment-u3:0".into(),
            offset: 0.0,
            mode: None,
        });
        let mut obs = reading.scroll_state.get();
        obs.ignore_manual_once = false;
        reading.scroll_state.set(obs);
    }
    keep_passage(&s, &mut tx);
    assert!(
        !s.transcript_display
            .reading()
            .scroll_state
            .get()
            .ignore_manual_once,
        "keep_passage must stay blocked while jump_user is in flight"
    );
    reader::preserve_anchor_in_place(&mut s);
    assert!(
        !s.reader.as_ref().unwrap().has_pending_scroll(),
        "preserve_anchor_in_place must stay blocked while jump_user is in flight"
    );

    // First layout observation for top row u1 keeps bottom-clamped active_jump u3
    // while consuming the in-flight state so keep_passage and preserve_anchor_in_place resume.
    s.transcript_display
        .reading_mut()
        .record("u1", 100.0, [0.0, 88.0, 500.0, 80.0]);
    assert_eq!(s.transcript_display.reading().active_jump(), Some("u3"));
    assert!(!s.transcript_display.reading().has_pending_user_jump());

    s.transcript_display.reading_mut().passage = Some(Passage {
        message: "u1".into(),
        key: "fragment-u1:0".into(),
        offset: -12.0,
        mode: None,
    });
    keep_passage(&s, &mut tx);
    assert!(
        s.transcript_display
            .reading()
            .scroll_state
            .get()
            .ignore_manual_once,
        "keep_passage must work once bottom-clamped jump_user layout commits"
    );
    reader::preserve_anchor_in_place(&mut s);
    assert!(
        s.reader.as_ref().unwrap().has_pending_scroll(),
        "preserve_anchor_in_place must work once bottom-clamped jump_user layout commits"
    );

    // Follow-up jump_user still chains from the logical cursor u3 -> u2, and scroll_seq
    // advancement consumes the in-flight state without requiring a manual scroll.
    assert!(jump_user(&mut s, true, &mut tx));
    assert_eq!(s.transcript_display.reading().active_jump(), Some("u2"));
    assert!(s.transcript_display.reading().has_pending_user_jump());
    let mut obs = s.transcript_display.reading().scroll_state.get();
    obs.seq += 1;
    s.transcript_display.reading().scroll_state.set(obs);
    assert_eq!(s.transcript_display.reading().active_jump(), Some("u2"));
    assert!(!s.transcript_display.reading().has_pending_user_jump());

    // Async outline lookup remains in flight until superseded by a manual scroll.
    let (_send, recv) = codenomad_client::bounded(1);
    let manual_seq = s.transcript_display.reading().manual_scroll_seq();
    s.transcript_display.reading_mut().lookup = Some(Jump {
        scope: s.input_scope.clone(),
        position: Some("u2".into()),
        manual_seq,
        steps: vec![true],
        result: recv,
    });
    assert!(s.transcript_display.reading().has_pending_user_jump());
    s.transcript_display.reading().bump_manual_scroll();
    assert!(!s.transcript_display.reading().has_pending_user_jump());
}
