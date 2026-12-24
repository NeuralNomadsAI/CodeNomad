use super::super::*;
use crate::chat::reading::Reading;
use crate::init;

#[test]
fn losing_the_tail_preview_restores_the_original_confirmed_window() {
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let row = |id| {
        crate::history::decode_message(&serde_json::json!({
            "id":id, "type":"user", "text":"Passage"
        }))
        .unwrap()
        .into()
    };
    let (mut reader, _lane) = Reader::open();
    reader.install(true);
    let reading = Reading::default();
    reader.jump_latest(&reading);
    let mut displayed = vec![row("confirmed")];
    let mut can_older = false;
    for id in ["first-preview", "newer-preview"] {
        assert!(reader.preview_latest(
            backend.history_fence(),
            &reading,
            (&mut displayed, &mut can_older),
            crate::history::Page {
                rows: vec![row(id)],
                older: Some(serde_json::json!({"kind":"before","messageID":id})),
                newer: None,
                running: true,
                user_file_references: false,
            }
        ));
        assert_eq!(displayed[0].id, id);
        assert!(can_older);
    }
    let (restored, can_older) = reader.expire_preview().unwrap();
    assert_eq!(restored[0].id, "confirmed");
    assert!(!can_older);
}

#[test]
fn a_live_preview_drops_the_watch_of_the_prefetched_or_cached_preview_it_replaces() {
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let page = |id: &str| crate::history::Page {
        rows: vec![
            crate::history::decode_message(&serde_json::json!({
                "id": id, "type": "user", "text": "Passage"
            }))
            .unwrap()
            .into(),
        ],
        older: None,
        newer: None,
        running: false,
        user_file_references: false,
    };
    // Live InitialWindowPreview (the event path) over a prefetched/cached one.
    let (mut reader, _lane) = Reader::open();
    reader.provisional_window = Some(Box::new(backend.history_fence().prefetched_window_fence()));
    reader.cached_preview = true;
    assert!(reader.mark_initial_preview(backend.history_fence()));
    assert!(reader.provisional_window.is_none() && !reader.cached_preview);
    // A cached snapshot marks itself cached again.
    assert!(reader.mark_cached_preview(backend.history_fence()));
    assert!(reader.cached_preview);

    // Initial live preview over a prefetched/cached one.
    let (mut reader, _lane) = Reader::open();
    reader.provisional_window = Some(Box::new(backend.history_fence().prefetched_window_fence()));
    reader.cached_preview = true;
    assert!(reader.preview_initial(backend.history_fence(), &page("live")));
    assert!(reader.provisional_window.is_none() && !reader.cached_preview);

    // Latest live preview over a prefetched/cached one.
    let (mut reader, _lane) = Reader::open();
    reader.install(true);
    let reading = Reading::default();
    reader.jump_latest(&reading);
    reader.provisional_window = Some(Box::new(backend.history_fence().prefetched_window_fence()));
    reader.cached_preview = true;
    let (mut displayed, mut can_older) = (Vec::new(), false);
    assert!(reader.preview_latest(
        backend.history_fence(),
        &reading,
        (&mut displayed, &mut can_older),
        page("latest"),
    ));
    assert!(reader.provisional_window.is_none() && !reader.cached_preview);
}

#[test]
fn take_prefetched_leaves_provisional_window_unset_and_clears_unhydrated_preview() {
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let page = crate::history::Page {
        rows: vec![
            crate::history::decode_message(&serde_json::json!({
                "id": "prefetched-1", "type": "user", "text": "Hydrated row"
            }))
            .unwrap()
            .into(),
        ],
        older: None,
        newer: None,
        running: false,
        user_file_references: false,
    };

    let (mut reader, _lane) = Reader::open();
    assert!(reader.mark_unhydrated_cached_preview(backend.history_fence()));
    assert!(reader.has_unhydrated_preview());

    let (tx, rx) = bounded(1);
    tx.try_send(("stamp-1".into(), page)).unwrap();
    reader.prefetch(
        "stamp-1".into(),
        rx,
        backend.history_fence().prefetched_window_fence(),
    );
    let taken = reader
        .take_prefetched()
        .expect("prefetched window should upgrade an unhydrated disk preview");
    assert_eq!(taken.rows.len(), 1);
    assert!(
        reader.provisional_window.is_none(),
        "take_prefetched must fence only on HistoryFence so live SSE events cannot wipe the preview to black"
    );
    assert!(!reader.has_unhydrated_preview());
    assert!(!reader.provisional_expired());
}

#[test]
fn recall_hydration_can_follow_only_an_installed_visible_window() {
    let (mut reader, _) = Reader::open();
    assert!(!reader.has_visible_window());
    reader.install(false);
    assert!(reader.has_visible_window());
    reader.stop_content();
    assert!(!reader.has_visible_window());
    reader.resume(Bookmark::Latest);
    assert!(!reader.has_visible_window());
    reader.install(false);
    assert!(reader.has_visible_window());
}

#[test]
fn receipt_updates_the_bookmark_of_a_hidden_optimistic_row() {
    let mut state = init();
    let (mut reader, lane) = Reader::open();
    reader.resume(Bookmark::Message {
        id: "attempt".into(),
        offset: -15.0,
    });
    reader.stop_content();
    state.reader = Some(reader);
    settle_bookmark(&mut state, "attempt", Some("confirmed"));
    assert!(lane.demand.current().target.is_none());
    assert_eq!(
        state.reader.as_ref().unwrap().bookmark,
        Bookmark::Message {
            id: "confirmed".into(),
            offset: -15.0,
        }
    );
    settle_bookmark(&mut state, "confirmed", None);
    assert_eq!(state.reader.as_ref().unwrap().bookmark, Bookmark::Latest);
}
