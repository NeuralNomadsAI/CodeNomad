//! A conversation clicked while OpenCode reconnects: shown from memory, bound, then installed.
use super::super::bounded;
use super::{Gates, SETTLE_DEADLINE, ux_fixture, ux_state};
use crate::{State, backend::Backend, catalog::Project};
use rune::{Env, Runtime};
use serde_json::json;
use std::time::{Duration, Instant};

#[test]
fn a_click_during_a_reconnection_never_empties_the_copy_on_screen() {
    click_during_a_reconnection(false);
}

#[test]
fn a_click_during_a_reconnection_keeps_a_place_saved_higher_up() {
    click_during_a_reconnection(true);
}

pub(super) async fn frame(rt: &mut Runtime<State>, start: Instant) {
    rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
    rt.frame(1.0 / 60.0);
    tokio::time::sleep(Duration::from_millis(10)).await;
}

pub(super) fn opened(rt: &Runtime<State>, id: &str) -> bool {
    crate::workspace::active_session(&rt.state) == Some(id)
        && rt
            .state
            .reader
            .as_ref()
            .is_some_and(|reader| !reader.provisional() && reader.has_visible_window())
}

pub(super) async fn open(rt: &mut Runtime<State>, start: Instant, id: &str) {
    rt.update(|s, tx| super::super::choose(s, id.into(), tx));
    let deadline = Instant::now() + SETTLE_DEADLINE;
    while !opened(rt, id) {
        assert!(Instant::now() < deadline, "could not open {id}");
        frame(rt, start).await;
    }
}

fn assert_shown(rt: &mut Runtime<State>, higher_up: bool, step: &str) {
    assert!(
        rt.find("history-loading-skeleton").is_none(),
        "{step}: the copy was replaced by the loading state"
    );
    let screen = rt.accessibility_json().to_string();
    assert!(
        screen.contains("warm user turn") || screen.contains("warm assistant reply"),
        "{step}: the screen lost the conversation"
    );
    if higher_up {
        assert_eq!(
            rt.scroll_at_bottom("history"),
            Some(false),
            "{step}: the end of the conversation replaced the saved place"
        );
    }
}

fn click_during_a_reconnection(higher_up: bool) {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (backend, _server, frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = ux_state(&backend);
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();

        open(&mut rt, start, "ses-warm").await;
        for _ in 0..3 {
            frame(&mut rt, start).await;
        }
        if higher_up {
            for _ in 0..8 {
                rt.wheel(700.0, 420.0, 180.0);
                rt.frame(1.0 / 60.0);
            }
            assert_eq!(rt.scroll_at_bottom("history"), Some(false));
        }
        let bounds = rt.state.tool_diff_preferences.history_bounds.get();
        let reader = rt.state.reader.as_ref().unwrap();
        let saved = reader.bookmark_at(rt.state.transcript_display.reading(), bounds);
        open(&mut rt, start, "ses-a").await;

        let (release_placement, placement_gate) = bounded(1);
        let (release_window, window_gate) = bounded(1);
        *gates.placement.lock().unwrap() = Some(placement_gate);
        *gates.window.lock().unwrap() = Some(window_gate);
        let clicked = Instant::now();
        rt.update(|s, tx| super::super::choose(s, "ses-warm".into(), tx));
        rt.frame(1.0 / 60.0);
        assert_shown(&mut rt, higher_up, "on the click");

        // OpenCode comes back while the placement of the click is still being read.
        for status in ["disconnected", "connected"] {
            let frame =
                json!({"type": "instance.eventStatus", "instanceId": "owned", "status": status});
            frames.send(frame).await.unwrap();
        }
        let connected = json!({"type": "instance.event", "instanceId": "owned", "event": {"type": "server.connected"}});
        frames.send(connected).await.unwrap();
        for _ in 0..30 {
            frame(&mut rt, start).await;
            assert_shown(&mut rt, higher_up, "reconnecting");
        }
        drop(release_placement);

        let deadline = Instant::now() + SETTLE_DEADLINE;
        let mut bound = 0;
        while bound < 40 {
            assert!(Instant::now() < deadline, "ses-warm was not bound");
            frame(&mut rt, start).await;
            assert_shown(&mut rt, higher_up, "bound, before its window");
            bound += usize::from(crate::workspace::active_session(&rt.state) == Some("ses-warm"));
        }
        assert!(
            gates.count_after("placement", clicked) >= 2,
            "the reconnection must have outdated the first placement"
        );

        drop(release_window);
        while !opened(&rt, "ses-warm") {
            assert!(Instant::now() < deadline, "no window for ses-warm");
            frame(&mut rt, start).await;
            assert_shown(&mut rt, higher_up, "installing the window");
        }
        for _ in 0..5 {
            frame(&mut rt, start).await;
            assert_shown(&mut rt, higher_up, "window installed");
        }
        if higher_up {
            assert_eq!(rt.state.reader.as_ref().unwrap().bookmark(), &saved);
        }
    });
}

/// Undone elsewhere during an outage, on a message older than the first row of the kept copy.
#[test]
fn a_copy_kept_through_an_outage_never_shows_what_was_undone() {
    copy_older_than_the_undo(false);
}

/// The same with the copy of an earlier run of the application.
#[test]
fn a_copy_read_from_disk_never_shows_what_was_undone() {
    copy_older_than_the_undo(true);
}

fn copy_older_than_the_undo(from_disk: bool) {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (backend, _server, frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = ux_state(&backend);
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial.clone(), None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();
        open(&mut rt, start, "ses-warm").await;
        for _ in 0..3 {
            frame(&mut rt, start).await;
        }
        open(&mut rt, start, "ses-a").await;

        let (_release_window, window_gate) = bounded(1);
        *gates.window.lock().unwrap() = Some(window_gate);
        let deadline = Instant::now() + SETTLE_DEADLINE;
        if from_disk {
            rt.update(|s, _| {
                let saved = s.session_snapshots.encode_disk_bytes_for_test();
                s.session_snapshots.clear();
                s.session_snapshots.load_disk_bytes_for_test(&saved);
            });
        } else {
            let before = initial.history_fence();
            for status in ["disconnected", "connected"] {
                let frame = json!({"type": "instance.eventStatus", "instanceId": "owned", "status": status});
                frames.send(frame).await.unwrap();
            }
            while before.placement_current() {
                assert!(Instant::now() < deadline, "the connection was not lost");
                frame(&mut rt, start).await;
            }
            backend.attest_server().await.unwrap();
        }
        // The click reads the placement, then the undo lands before anything confirms it.
        let project = rt.state.screen.launcher().unwrap().project.clone().unwrap();
        let (candidate, _, _, stamp, _) = initial
            .bind_history_selection_with_revert(&project, "ses-warm", false)
            .await
            .unwrap();
        gates
            .reverted
            .lock()
            .unwrap()
            .insert("ses-warm".into(), "warm-before".into());

        let bound = Instant::now();
        rt.update(|s, tx| {
            let cold = super::super::selection::ColdHistory {
                stamp: Some(stamp),
                revert_boundary: None,
                window: None,
                fast_tail: None,
                fence: candidate.history_fence(),
                selection: true,
                shown: None,
                undo: None,
            };
            let title = "ses-warm".into();
            super::super::sessions::bind_selected(
                s,
                candidate,
                title,
                None,
                "root",
                Some(cold),
                tx,
            );
        });
        assert!(
            !rt.state.messages.is_empty()
                && rt
                    .state
                    .reader
                    .as_ref()
                    .is_some_and(|reader| reader.provisional()),
            "the kept copy was not shown"
        );
        undo_is_read(&mut rt, start).await;
        for _ in 0..20 {
            frame(&mut rt, start).await;
        }
        let screen = rt.accessibility_json().to_string();
        assert!(
            !screen.contains("warm user turn") && !screen.contains("warm assistant reply"),
            "undone messages are shown"
        );
        assert!(
            rt.find("history-loading-skeleton").is_some(),
            "the conversation area is empty"
        );
        assert!(
            gates.count_after("fast-tail", bound) >= 1,
            "no one asked for the last messages"
        );
    });
}

/// The conversation on screen knows where its undo cuts it.
async fn undo_is_read(rt: &mut Runtime<State>, start: Instant) {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    while rt
        .state
        .transcript_display
        .messages
        .confirmed_revert()
        .is_none()
    {
        assert!(Instant::now() < deadline, "the undo was not read");
        frame(rt, start).await;
    }
}

/// The session list, as read at start, says where an undo cuts `id`.
async fn list_says_undone(backend: &Backend, gates: &Gates, id: &str, boundary: &str) {
    gates
        .reverted
        .lock()
        .unwrap()
        .insert(id.into(), boundary.into());
    let project = Project {
        id: "owned".into(),
        path: "/private".into(),
        temporary: false,
    };
    backend.sessions(&project, None).await.unwrap();
}

/// Where the copy shown on the click comes from.
#[derive(Clone, Copy, PartialEq)]
enum Copy {
    Memory,
    /// Written to the profile's file, then read back.
    File,
    /// The same, written without the boundary it was cut at, as before that field.
    OlderFile,
}

/// Undone elsewhere while the application was closed: the copy on disk still holds it.
#[test]
fn a_copy_read_from_disk_is_painted_at_once_cut_at_the_listed_undo() {
    saved_copy_and_a_listed_undo(Copy::File, false);
}

/// Its rows end before the undo, so only the boundary kept with them can prove it.
#[test]
fn a_copy_saved_under_an_undo_paints_on_the_first_frame() {
    saved_copy_and_a_listed_undo(Copy::File, true);
}

#[test]
fn an_older_copy_without_the_boundary_waits_for_the_session_read() {
    saved_copy_and_a_listed_undo(Copy::OlderFile, true);
}

#[test]
fn a_copy_held_in_memory_is_painted_at_once_cut_at_the_listed_undo() {
    saved_copy_and_a_listed_undo(Copy::Memory, false);
}

#[test]
fn a_copy_held_in_memory_and_saved_under_the_undo_is_painted_at_once() {
    saved_copy_and_a_listed_undo(Copy::Memory, true);
}

/// Drops the copies in memory once the file holds them, and reads the file again.
async fn read_back_from_file(
    rt: &mut Runtime<State>,
    start: Instant,
    store: &crate::platform::storage::Store,
    copy: Copy,
    boundary: Option<&str>,
) {
    use crate::chat::session_cache::FILE;
    let deadline = Instant::now() + SETTLE_DEADLINE;
    let written = loop {
        frame(rt, start).await;
        let written = store.load_startup_cache(FILE, 1 << 20).await.unwrap();
        if written == Some(rt.state.session_snapshots.encode_disk_bytes_for_test()) {
            break written.unwrap();
        }
        assert!(Instant::now() < deadline, "the copies were not written");
    };
    let mut entries: Vec<Vec<serde_json::Value>> = serde_json::from_slice(&written).unwrap();
    let warm = entries.iter().find(|entry| entry[2] == "ses-warm").unwrap();
    assert_eq!(
        warm[7].as_str(),
        boundary,
        "the boundary kept with the copy"
    );
    if copy == Copy::OlderFile {
        entries.iter_mut().for_each(|entry| entry.truncate(7));
        let older = serde_json::to_vec(&entries).unwrap();
        store
            .start_save_startup_cache(FILE, 1 << 20, move || older)
            .await
            .unwrap();
    }
    rt.update(|s, _| s.session_snapshots.clear_saved());
    while rt.state.session_snapshots.entry_count() < entries.len() {
        assert!(Instant::now() < deadline, "the file was not read");
        frame(rt, start).await;
    }
}

/// Shown before its window, a copy never carries an undone message nor allows a write.
fn saved_copy_and_a_listed_undo(copy: Copy, saved_under_it: bool) {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (backend, _server, _frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = ux_state(&backend);
        let profile = std::env::temp_dir().join(codenomad_client::http::client_id().unwrap());
        std::fs::create_dir(&profile).unwrap();
        let store = crate::platform::storage::Store::open(profile.join("rune"))
            .await
            .unwrap();
        if copy != Copy::Memory {
            state
                .workspace
                .as_mut()
                .unwrap()
                .fixture_store(store.clone());
        }
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();
        if saved_under_it {
            list_says_undone(&backend, &gates, "ses-warm", "warm-20").await;
        }
        open(&mut rt, start, "ses-warm").await;
        if saved_under_it {
            // The copy kept on leaving holds the boundary only once it is read.
            undo_is_read(&mut rt, start).await;
        }
        open(&mut rt, start, "ses-a").await;
        if copy != Copy::Memory {
            let boundary = saved_under_it.then_some("warm-20");
            read_back_from_file(&mut rt, start, &store, copy, boundary).await;
        }
        list_says_undone(&backend, &gates, "ses-warm", "warm-20").await;
        let (release_placement, placement_gate) = bounded(1);
        let (_hold_window, window_gate) = bounded(1);
        let (_hold_tail, tail_gate) = bounded(1);
        *gates.placement.lock().unwrap() = Some(placement_gate);
        *gates.window.lock().unwrap() = Some(window_gate);
        *gates.fast_tail.lock().unwrap() = Some(tail_gate);
        let assert_cut = |rt: &mut Runtime<State>, painted: bool| {
            let screen = rt.accessibility_json().to_string();
            assert_eq!(screen.contains("reply 19"), painted, "the copy on screen");
            assert!(
                ["user turn 20", "reply 21", "user turn 22", "reply 23"]
                    .iter()
                    .all(|text| !screen.contains(text)),
                "undone messages are shown"
            );
        };
        rt.update(|s, tx| super::super::choose(s, "ses-warm".into(), tx));
        rt.frame(1.0 / 60.0);
        assert_cut(&mut rt, copy != Copy::OlderFile);
        drop(release_placement);
        let deadline = Instant::now() + SETTLE_DEADLINE;
        while crate::workspace::active_session(&rt.state) != Some("ses-warm") {
            assert!(Instant::now() < deadline, "ses-warm was not bound");
            frame(&mut rt, start).await;
        }
        for _ in 0..20 {
            frame(&mut rt, start).await;
            assert_cut(&mut rt, true);
            assert_eq!(
                (
                    crate::chat::message_actions::writes(&rt.state),
                    crate::shell::command_palette::history_writes(&rt.state)[0],
                ),
                ([false; 3], false),
                "a write needing the window is offered before it"
            );
        }
        drop((rt, store));
        let _ = std::fs::remove_dir_all(profile);
    });
}

#[test]
fn last_messages_painted_before_the_session_read_are_cut_at_the_listed_undo() {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (backend, _server, _frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = ux_state(&backend);
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();
        open(&mut rt, start, "ses-a").await;
        list_says_undone(&backend, &gates, "ses-cold", "cold-30").await;
        let (_hold_placement, placement_gate) = bounded(1);
        let (_hold_window, window_gate) = bounded(1);
        *gates.placement.lock().unwrap() = Some(placement_gate);
        *gates.window.lock().unwrap() = Some(window_gate);
        rt.update(|s, tx| super::super::choose(s, "ses-cold".into(), tx));
        let deadline = Instant::now() + SETTLE_DEADLINE;
        while super::super::pending_warm_preview(&rt.state).is_none() {
            assert!(
                Instant::now() < deadline,
                "the last messages did not arrive"
            );
            frame(&mut rt, start).await;
        }
        rt.frame(1.0 / 60.0);
        let screen = rt.accessibility_json().to_string();
        assert!(
            screen.contains("reply 29"),
            "the last messages are not shown"
        );
        assert!(
            !screen.contains("user turn 30") && !screen.contains("reply 35"),
            "undone messages are shown"
        );
    });
}

#[test]
fn an_undo_taking_the_whole_fast_tail_reads_further_back() {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (backend, _server, _frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = ux_state(&backend);
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();
        open(&mut rt, start, "ses-a").await;
        // 36 messages, the last 11 undone: one of the last 12 is left.
        gates
            .reverted
            .lock()
            .unwrap()
            .insert("ses-cold".into(), "cold-25".into());
        let (release_placement, placement_gate) = bounded(1);
        let (_hold_window, window_gate) = bounded(1);
        *gates.placement.lock().unwrap() = Some(placement_gate);
        *gates.window.lock().unwrap() = Some(window_gate);
        rt.update(|s, tx| super::super::choose(s, "ses-cold".into(), tx));
        let deadline = Instant::now() + SETTLE_DEADLINE;
        // The last messages are painted before the session says what is undone.
        while super::super::pending_warm_preview(&rt.state).is_none() {
            assert!(
                Instant::now() < deadline,
                "the last messages did not arrive"
            );
            frame(&mut rt, start).await;
        }
        drop(release_placement);
        while crate::workspace::active_session(&rt.state) != Some("ses-cold")
            || rt.state.messages.len() < 25
        {
            assert!(Instant::now() < deadline, "the area was not filled");
            frame(&mut rt, start).await;
            assert!(
                crate::workspace::active_session(&rt.state) != Some("ses-cold")
                    || rt
                        .state
                        .messages
                        .iter()
                        .all(|row| row.id.as_str() < "cold-25"),
                "undone messages are kept on screen"
            );
        }
    });
}
