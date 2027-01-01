use super::{Gates, ux_fixture, ux_state};
use crate::{State, chat::reading::Bookmark};
use rune::{Env, Runtime};
use std::{
    sync::atomic::Ordering::SeqCst,
    time::{Duration, Instant},
};

pub(super) fn open(backend: &super::Backend, disk: Option<&[u8]>) -> Runtime<State> {
    let (mut state, initial) = ux_state(backend);
    if let Some(bytes) = disk {
        state.session_snapshots.load_disk_bytes_for_test(bytes);
    }
    crate::git::connected_placed(&mut state, &initial, "root");
    crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
    Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0))
}

pub(super) async fn pump_until(
    rt: &mut Runtime<State>,
    start: Instant,
    what: &str,
    done: impl Fn(&State) -> bool,
) {
    let deadline = Instant::now() + super::SETTLE_DEADLINE;
    while !done(&rt.state) {
        rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
        rt.frame(1.0 / 60.0);
        assert!(Instant::now() < deadline, "{what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// The conversation is read from the server, at its place, and that place is recorded.
async fn settle(rt: &mut Runtime<State>, start: Instant, id: &str) {
    // The fixture's first conversation is bound outside the launcher: it records nothing until
    // another one was opened, with a step back to it.
    let unrecorded = |s: &State| {
        id == "ses-a"
            && !super::super::can_visit(s, true)
            && s.reader
                .as_ref()
                .is_some_and(|reader| reader.snapshot_scope.is_none())
    };
    pump_until(rt, start, "did not settle", |s| {
        crate::workspace::active_session(s) == Some(id)
            && s.reader.as_ref().is_some_and(|reader| {
                !reader.provisional()
                    && !reader.is_resuming()
                    && !reader.has_pending_scroll()
                    && reader.has_visible_window()
            })
    })
    .await;
    pump_until(rt, start, "did not record", |s| {
        unrecorded(s) || crate::chat::session_cache::place_recorded(s)
    })
    .await;
}

pub(super) async fn choose(rt: &mut Runtime<State>, start: Instant, id: &str) {
    rt.update(|s, tx| super::super::choose(s, id.into(), tx));
    settle(rt, start, id).await;
}

/// Opens `ses-cold` on an older message, as "Open conversation" of a history search does.
pub(super) async fn open_result(rt: &mut Runtime<State>, start: Instant, backend: &super::Backend) {
    let project = rt
        .state
        .screen
        .launcher()
        .and_then(|l| l.project.clone())
        .unwrap();
    let fence = backend
        .history_selection_candidate(&project, "ses-cold")
        .unwrap()
        .history_fence();
    let (bound, session, slug, stamp) = backend
        .bind_history_selection(&project, "ses-cold", false)
        .await
        .unwrap();
    rt.update(|s, tx| {
        let proof = Some((fence, stamp));
        crate::launcher::bind_search(s, bound, session.title, &slug, "cold-08".into(), proof, tx);
    });
    settle(rt, start, "ses-cold").await;
}

pub(super) fn place(rt: &Runtime<State>) -> (String, f32) {
    let bounds = rt.state.tool_diff_preferences.history_bounds.get();
    match rt
        .state
        .transcript_display
        .reading()
        .live_bookmark(bounds, rt.state.history_detached)
    {
        Bookmark::Message { id, offset } => (id, offset),
        Bookmark::Latest => panic!("expected an older message, the view is at the end"),
    }
}

/// What the last frame painted, for a failure only seen on a loaded CI machine.
pub(super) fn painted(rt: &Runtime<State>) -> String {
    let rows: Vec<_> = rt
        .state
        .messages
        .iter()
        .filter_map(|row| Some((row.id.as_str(), rt.presented(&row.id)?.0)))
        .collect();
    let reading = rt.state.transcript_display.reading();
    format!(
        "history {:?}, scroll {:?}, settling {}, rows {rows:?}",
        rt.presented("history").map(|shown| shown.0),
        reading.scroll_snapshot(),
        reading.restore_settling(),
    )
}

pub(super) fn assert_same_place(rt: &Runtime<State>, saved: &(String, f32)) {
    let now = place(rt);
    assert_eq!(
        now.0, saved.0,
        "the conversation must come back on the same message"
    );
    assert!(
        (now.1 - saved.1).abs() < 4.0,
        "same place on screen: {} then {}",
        saved.1,
        now.1
    );
}

#[test]
fn an_older_page_comes_back_after_another_conversation_and_after_a_restart() {
    crate::platform::block_on(async {
        let gates = Gates::default();
        gates.paged.store(true, SeqCst);
        let (backend, _server, _frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let mut rt = open(&backend, None);
        let start = Instant::now();
        choose(&mut rt, start, "ses-a").await;

        open_result(&mut rt, start, &backend).await;
        assert!(rt.state.history_detached, "the result is on an older page");
        let saved = place(&rt);

        choose(&mut rt, start, "ses-a").await;
        let since = Instant::now();
        rt.update(|s, tx| super::super::choose(s, "ses-cold".into(), tx));
        assert!(
            super::super::pending_warm_preview(&rt.state)
                .is_some_and(|(copy, _)| copy.messages.iter().any(|row| row.id == saved.0)),
            "the page that was left is painted at once"
        );
        settle(&mut rt, start, "ses-cold").await;
        assert_same_place(&rt, &saved);
        assert_eq!(
            gates.count_after("latest-cold", since),
            0,
            "the latest window would be dropped: it is not read"
        );

        // Closed while reading: nothing but what was recorded on the way.
        let disk = rt.state.session_snapshots.encode_disk_bytes_for_test();
        drop(rt);
        let mut rt = open(&backend, Some(&disk));
        let start = Instant::now();
        choose(&mut rt, start, "ses-a").await;
        let since = Instant::now();
        rt.update(|s, tx| super::super::choose(s, "ses-cold".into(), tx));
        assert!(
            super::super::pending_warm_preview(&rt.state).is_none(),
            "the disk holds the last messages: they are not painted before the older page"
        );
        settle(&mut rt, start, "ses-cold").await;
        assert_same_place(&rt, &saved);
        assert_eq!(gates.count_after("latest-cold", since), 0);
    });
}

/// Frames of the application, `wheel` pixels of scrolling before each.
pub(super) async fn run(rt: &mut Runtime<State>, start: Instant, millis: u64, wheel: f32) {
    let until = Instant::now() + Duration::from_millis(millis);
    while Instant::now() < until {
        if wheel != 0.0 {
            rt.wheel(700.0, 420.0, wheel);
        }
        rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
        rt.frame(1.0 / 60.0);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[test]
fn the_file_is_written_once_the_view_is_still_and_somewhere_new() {
    crate::platform::block_on(async {
        let (backend, _server, frames) = ux_fixture(Gates::default()).await;
        backend.attest_server().await.unwrap();
        let mut rt = open(&backend, None);
        let start = Instant::now();
        choose(&mut rt, start, "ses-rich").await;
        let native = |kind: &str, data: serde_json::Value| {
            serde_json::json!({"type": "instance.event", "instanceId": "owned",
                "event": {"type": kind, "created": 1_700_000_100_000u64, "data": data}})
        };
        let reply = |delta: Option<&str>| {
            let mut data = serde_json::json!(
                {"sessionID": "ses-rich", "assistantMessageID": "rich-live", "ordinal": 0});
            if let Some(delta) = delta {
                data["delta"] = delta.into();
                native("session.text.delta", data)
            } else {
                native("session.text.started", data)
            }
        };
        let before = rt.state.session_snapshots.disk_changes();

        // An answer streams under a reader at the end.
        let step = serde_json::json!({"sessionID": "ses-rich", "assistantMessageID": "rich-live"});
        frames
            .send(native("session.step.started", step))
            .await
            .unwrap();
        frames.send(reply(None)).await.unwrap();
        for _ in 0..40 {
            frames
                .send(reply(Some("more of the answer. ")))
                .await
                .unwrap();
            run(&mut rt, start, 40, 0.0).await;
        }
        assert!(
            rt.state.messages.iter().any(|row| row.id == "rich-live"),
            "the answer must have streamed"
        );
        assert_eq!(rt.scroll_at_bottom("history"), Some(true));
        assert_eq!(
            rt.state.session_snapshots.disk_changes(),
            before,
            "an answer streaming under a reader at the end writes nothing"
        );

        run(&mut rt, start, 1_200, 12.0).await;
        assert_eq!(rt.scroll_at_bottom("history"), Some(false));
        assert_eq!(
            rt.state.session_snapshots.disk_changes(),
            before,
            "nothing is written while the view moves"
        );
        run(&mut rt, start, 1_500, 0.0).await;
        assert_eq!(
            rt.state.session_snapshots.disk_changes(),
            before + 1,
            "the place where the view stopped is written once"
        );
    });
}

#[test]
fn a_reader_who_came_back_to_the_end_stays_there() {
    crate::platform::block_on(async {
        let (backend, _server, _frames) = ux_fixture(Gates::default()).await;
        backend.attest_server().await.unwrap();
        let mut rt = open(&backend, None);
        let start = Instant::now();
        // Too short to scroll: a wheel turn there is not a place.
        choose(&mut rt, start, "ses-usage-b").await;
        run(&mut rt, start, 200, 180.0).await;
        run(&mut rt, start, 800, 0.0).await;
        choose(&mut rt, start, "ses-rich").await;
        run(&mut rt, start, 300, 180.0).await;
        run(&mut rt, start, 800, 0.0).await;
        assert_eq!(rt.scroll_at_bottom("history"), Some(false));
        run(&mut rt, start, 600, -600.0).await;
        run(&mut rt, start, 800, 0.0).await;
        assert_eq!(rt.scroll_at_bottom("history"), Some(true));
        let disk = rt.state.session_snapshots.encode_disk_bytes_for_test();
        drop(rt);

        let mut rt = open(&backend, Some(&disk));
        let start = Instant::now();
        for id in ["ses-rich", "ses-usage-b"] {
            choose(&mut rt, start, id).await;
            let bounds = rt.state.tool_diff_preferences.history_bounds.get();
            let reader = rt.state.reader.as_ref().unwrap();
            assert_eq!(
                reader.bookmark_at(rt.state.transcript_display.reading(), bounds),
                Bookmark::Latest,
                "{id} must still follow its end"
            );
        }
    });
}

#[test]
fn a_history_unreadable_around_the_saved_place_shows_the_last_messages() {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (backend, _server, _frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let mut rt = open(&backend, None);
        let start = Instant::now();
        choose(&mut rt, start, "ses-rich").await;
        run(&mut rt, start, 300, 180.0).await;
        run(&mut rt, start, 800, 0.0).await;
        let disk = rt.state.session_snapshots.encode_disk_bytes_for_test();
        drop(rt);

        gates.unreadable_around.store(true, SeqCst);
        let mut rt = open(&backend, Some(&disk));
        let start = Instant::now();
        choose(&mut rt, start, "ses-a").await;
        rt.update(|s, tx| super::super::choose(s, "ses-rich".into(), tx));
        pump_until(&mut rt, start, "no message shown", |s| {
            crate::workspace::active_session(s) == Some("ses-rich") && !s.messages.is_empty()
        })
        .await;
    });
}

#[test]
fn a_position_scrolled_to_is_recorded_without_leaving_the_conversation() {
    crate::platform::block_on(async {
        let (backend, _server, _frames) = ux_fixture(Gates::default()).await;
        backend.attest_server().await.unwrap();
        let mut rt = open(&backend, None);
        let start = Instant::now();
        choose(&mut rt, start, "ses-rich").await;
        for _ in 0..3 {
            rt.wheel(700.0, 420.0, 180.0);
            rt.frame(1.0 / 60.0);
        }
        settle(&mut rt, start, "ses-rich").await;
        let saved = place(&rt);
        let disk = rt.state.session_snapshots.encode_disk_bytes_for_test();
        drop(rt);

        let mut rt = open(&backend, Some(&disk));
        let start = Instant::now();
        choose(&mut rt, start, "ses-a").await;
        choose(&mut rt, start, "ses-rich").await;
        assert_same_place(&rt, &saved);
    });
}

#[test]
fn a_place_reached_while_nothing_can_be_recorded_is_recorded_after() {
    crate::platform::block_on(async {
        let (backend, _server, _frames) = ux_fixture(Gates::default()).await;
        backend.attest_server().await.unwrap();
        let mut rt = open(&backend, None);
        let start = Instant::now();
        choose(&mut rt, start, "ses-rich").await;
        let before = rt.state.session_snapshots.disk_changes();
        for _ in 0..3 {
            rt.wheel(700.0, 420.0, 180.0);
            rt.frame(1.0 / 60.0);
        }
        rt.state.history_error = true;
        run(&mut rt, start, 900, 0.0).await;
        assert_eq!(rt.state.session_snapshots.disk_changes(), before);
        rt.state.history_error = false;
        run(&mut rt, start, 300, 0.0).await;
        assert_eq!(rt.state.session_snapshots.disk_changes(), before + 1);
    });
}

/// Back on the older page of `ses-cold` kept in memory, the read around its place held back until
/// the returned gate is dropped.
pub(super) async fn on_kept_page(
    rt: &mut Runtime<State>,
    start: Instant,
    backend: &super::Backend,
    gates: &Gates,
) -> codenomad_client::Sender<()> {
    choose(rt, start, "ses-a").await;
    open_result(rt, start, backend).await;
    choose(rt, start, "ses-a").await;
    let (release, held) = codenomad_client::bounded(1);
    *gates.window.lock().unwrap() = Some(held);
    rt.update(|s, tx| super::super::choose(s, "ses-cold".into(), tx));
    pump_until(rt, start, "the kept page was not bound", |s| {
        crate::workspace::active_session(s) == Some("ses-cold")
            && s.reader.is_some()
            && !s.messages.is_empty()
    })
    .await;
    release
}

/// A reply which starts in `session`.
fn reply_starts(session: &str, id: &str) -> serde_json::Value {
    serde_json::json!({"type": "instance.event", "instanceId": "owned",
        "event": {"type": "session.step.started", "created": 1_700_000_100_000u64,
            "data": {"sessionID": session, "assistantMessageID": id}}})
}

fn shows(s: &State, id: &str) -> bool {
    s.messages.iter().any(|row| row.id == id)
}

#[test]
fn live_messages_wait_while_a_kept_older_page_is_read() {
    crate::platform::block_on(async {
        let gates = Gates::default();
        gates.paged.store(true, SeqCst);
        let (backend, _server, frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let mut rt = open(&backend, None);
        let start = Instant::now();
        let release = on_kept_page(&mut rt, start, &backend, &gates).await;

        frames
            .send(reply_starts("ses-cold", "live-during"))
            .await
            .unwrap();
        run(&mut rt, start, 500, 0.0).await;
        assert!(
            !shows(&rt.state, "live-during"),
            "no hole after the older page"
        );

        gates.unreadable_around.store(true, SeqCst);
        drop(release);
        pump_until(&mut rt, start, "the read did not fail", |s| s.history_error).await;
        frames
            .send(reply_starts("ses-cold", "live-failed"))
            .await
            .unwrap();
        run(&mut rt, start, 500, 0.0).await;
        assert!(!shows(&rt.state, "live-failed"), "nor after a failed read");

        rt.update(|s, tx| crate::chat::reader::latest(s, tx));
        pump_until(&mut rt, start, "the end was not read", |s| {
            !s.history_detached && shows(s, "cold-35")
        })
        .await;
        frames
            .send(reply_starts("ses-cold", "live-latest"))
            .await
            .unwrap();
        pump_until(&mut rt, start, "live messages did not come back", |s| {
            shows(s, "live-latest")
        })
        .await;
    });
}

#[test]
fn the_end_of_a_kept_older_page_is_not_the_end_of_the_conversation() {
    crate::platform::block_on(async {
        let gates = Gates::default();
        gates.paged.store(true, SeqCst);
        let (backend, _server, _frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let mut rt = open(&backend, None);
        let start = Instant::now();
        let release = on_kept_page(&mut rt, start, &backend, &gates).await;

        // Up, then down again: a gesture which ends at the bottom of the kept page.
        run(&mut rt, start, 200, 180.0).await;
        run(&mut rt, start, 800, -600.0).await;
        assert_eq!(rt.scroll_at_bottom("history"), Some(true));
        let bounds = rt.state.tool_diff_preferences.history_bounds.get();
        let gap = rt.state.reader.as_ref().unwrap().has_gap();
        let reading = rt.state.transcript_display.reading();
        assert!(reading.live_bookmark(bounds, gap) != Bookmark::Latest);

        // A retry after a failed read asks for where the reader is, not for the end.
        gates.unreadable_around.store(true, SeqCst);
        drop(release);
        pump_until(&mut rt, start, "the read did not fail", |s| s.history_error).await;
        let left = place(&rt);
        gates.unreadable_around.store(false, SeqCst);
        rt.update(|s, tx| crate::chat::reader::retry(s, tx));
        settle(&mut rt, start, "ses-cold").await;
        assert!(
            rt.state.history_detached && !shows(&rt.state, "cold-35"),
            "the retry went to the end"
        );
        assert_same_place(&rt, &left);
    });
}

#[test]
fn an_undo_made_elsewhere_shows_no_undone_message_of_the_kept_page() {
    crate::platform::block_on(async {
        // Before the whole kept page, then inside it.
        for boundary in ["cold-02", "cold-10"] {
            let gates = Gates::default();
            gates.paged.store(true, SeqCst);
            let (backend, _server, frames) = ux_fixture(gates.clone()).await;
            backend.attest_server().await.unwrap();
            let mut rt = open(&backend, None);
            let start = Instant::now();
            choose(&mut rt, start, "ses-a").await;
            open_result(&mut rt, start, &backend).await;
            choose(&mut rt, start, "ses-a").await;

            gates
                .reverted
                .lock()
                .unwrap()
                .insert("ses-cold".into(), boundary.into());
            frames
                .send(
                    serde_json::json!({"type": "instance.event", "instanceId": "owned",
                    "event": {"type": "session.revert.staged", "created": 1_700_000_100_000u64,
                        "data": {"sessionID": "ses-cold", "revert": {"messageID": boundary}}}}),
                )
                .await
                .unwrap();
            run(&mut rt, start, 500, 0.0).await;

            let undone = |id: &str| id.starts_with("cold-") && id >= boundary;
            rt.update(|s, tx| super::super::choose(s, "ses-cold".into(), tx));
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                assert!(
                    super::super::pending_warm_preview(&rt.state)
                        .is_none_or(|(copy, _)| !copy.messages.iter().any(|row| undone(&row.id))),
                    "undone before the read, at {boundary}"
                );
                assert!(
                    !rt.state.messages.iter().any(|row| undone(&row.id)),
                    "undone once bound, at {boundary}"
                );
                run(&mut rt, start, 10, 0.0).await;
            }
            assert_eq!(
                crate::workspace::active_session(&rt.state),
                Some("ses-cold")
            );
        }
    });
}

/// Without a copy in memory the history is read again, in the same visit as after a restart.
#[test]
fn a_place_read_again_comes_back_to_the_pixel() {
    // Prose alone, then reasoning and tool cards.
    for session in ["ses-cold", "ses-rich"] {
        crate::platform::block_on(async {
            let (backend, _server, _frames) = ux_fixture(Gates::default()).await;
            backend.attest_server().await.unwrap();
            let mut rt = open(&backend, None);
            let start = Instant::now();
            choose(&mut rt, start, session).await;
            for _ in 0..3 {
                rt.wheel(700.0, 420.0, 120.0);
                rt.frame(1.0 / 60.0);
            }
            run(&mut rt, start, 1200, 0.0).await;
            let left = place(&rt);
            assert!(left.1 < 0.0, "inside a row: {left:?}");
            let was = painted(&rt);

            choose(&mut rt, start, "ses-a").await;
            rt.state.session_snapshots.drop_rows("owned", session, None);
            let disk = rt.state.session_snapshots.encode_disk_bytes_for_test();
            choose(&mut rt, start, session).await;
            assert_eq!(
                place(&rt),
                left,
                "in the same visit: {was}, then {}",
                painted(&rt)
            );
            drop(rt);

            let mut rt = open(&backend, Some(&disk));
            let start = Instant::now();
            choose(&mut rt, start, "ses-a").await;
            choose(&mut rt, start, session).await;
            assert_eq!(
                place(&rt),
                left,
                "after a restart: {was}, then {}",
                painted(&rt)
            );
        });
    }
}
