//! Once the history changed under the reader, only where it reads is kept until the conversation
//! is opened again.
use super::reading_position::{
    assert_same_place, choose, open, open_result, place, pump_until, run,
};
use super::{Gates, bounded, ux_fixture};
use crate::State;
use codenomad_client::Sender;
use rune::{Runtime, TextEdit};
use serde_json::{Value, json};
use std::{sync::atomic::Ordering::SeqCst, time::Instant};

const TEXTS: [&str; 2] = ["cold user turn", "cold assistant reply"];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Change {
    UndoHere,
    UndoElsewhere,
    Redo,
    Committed,
    Cleanup,
}

pub(super) fn native(kind: &str, data: Value) -> Value {
    json!({"type": "instance.event", "instanceId": "owned",
        "event": {"type": kind, "created": 1_700_000_100_000u64, "data": data}})
}

/// Another window stages an undo at `boundary`, or clears it.
async fn undo(gates: &Gates, frames: &Sender<Value>, boundary: Option<&str>) {
    let event = match boundary {
        Some(at) => {
            let mut reverted = gates.reverted.lock().unwrap();
            reverted.insert("ses-cold".into(), at.into());
            let data = json!({"sessionID": "ses-cold", "revert": {"messageID": at}});
            native("session.revert.staged", data)
        }
        None => {
            gates.reverted.lock().unwrap().clear();
            native("session.revert.cleared", json!({"sessionID": "ses-cold"}))
        }
    };
    frames.send(event).await.unwrap();
}

/// Waits until the application has handled a change: sending it proves nothing, and the
/// conversation read before it already looks settled.
async fn noted(rt: &mut Runtime<State>, start: Instant) {
    pump_until(rt, start, "change not handled", |s| {
        s.reader.as_ref().is_some_and(|r| r.history_changed)
    })
    .await;
}

fn shows(s: &State, id: &str) -> bool {
    let rows = s.transcript_display.messages.visible(&s.messages);
    rows.iter().any(|row| row.id == id)
}

async fn read_again(rt: &mut Runtime<State>, start: Instant) {
    run(rt, start, 2000, 0.0).await;
    pump_until(rt, start, "not read again", |s| {
        s.reader
            .as_ref()
            .is_some_and(|r| !r.is_resuming() && r.has_visible_window())
    })
    .await;
}

async fn read_higher(rt: &mut Runtime<State>, start: Instant) -> (String, f32) {
    for _ in 0..3 {
        rt.wheel(700.0, 420.0, 120.0);
        rt.frame(1.0 / 60.0);
    }
    run(rt, start, 1200, 0.0).await;
    place(rt)
}

/// The file as it would be left now, which must hold no text of any message.
fn file_without_messages(rt: &Runtime<State>) -> Vec<u8> {
    let disk = rt.state.session_snapshots.encode_disk_bytes_for_test();
    let saved = String::from_utf8_lossy(&disk);
    assert!(TEXTS.iter().all(|text| !saved.contains(text)), "{saved}");
    disk
}

async fn restart(backend: &super::Backend, disk: &[u8]) -> (Runtime<State>, Instant) {
    let mut rt = open(backend, Some(disk));
    let start = Instant::now();
    choose(&mut rt, start, "ses-a").await;
    (rt, start)
}

#[test]
fn a_place_read_after_the_history_changed_is_kept_without_any_row() {
    use Change::{Cleanup, Committed, Redo, UndoElsewhere, UndoHere};
    for change in [UndoHere, UndoElsewhere, Redo, Committed, Cleanup] {
        eprintln!("case {change:?}");
        crate::platform::block_on(async {
            let gates = Gates::default();
            let (backend, _server, frames) = ux_fixture(gates.clone()).await;
            backend.attest_server().await.unwrap();
            let mut rt = open(&backend, None);
            let start = Instant::now();
            choose(&mut rt, start, "ses-cold").await;

            match change {
                UndoHere => {
                    rt.state.draft = TextEdit::new("/undo");
                    rt.update(|s, tx| crate::composer::send(s, tx, false));
                    pump_until(&mut rt, start, "not staged", |_| {
                        gates.reverted.lock().unwrap().contains_key("ses-cold")
                    })
                    .await;
                    undo(&gates, &frames, Some("cold-34")).await;
                }
                UndoElsewhere => undo(&gates, &frames, Some("cold-34")).await,
                Redo => {
                    undo(&gates, &frames, Some("cold-34")).await;
                    pump_until(&mut rt, start, "not undone", |s| !shows(s, "cold-35")).await;
                    undo(&gates, &frames, None).await;
                    pump_until(&mut rt, start, "not redone", |s| shows(s, "cold-35")).await;
                }
                Committed => {
                    let data = json!({"sessionID": "ses-cold", "to": "cold-34"});
                    let committed = native("session.revert.committed", data);
                    frames.send(committed).await.unwrap();
                }
                Cleanup => {
                    let data = json!({"sessionID": "ses-cold"});
                    let pruned = native("rpc.codenomad.session-pruning.pruned", data);
                    frames.send(pruned).await.unwrap();
                }
            }
            noted(&mut rt, start).await;
            read_again(&mut rt, start).await;
            let left = read_higher(&mut rt, start).await;
            // Closed while reading: nothing but what was recorded on the way.
            let disk = file_without_messages(&rt);
            assert!(rt.state.session_snapshots.retained_bytes() < 2048);

            // Opened again in the same visit: read from the server, and its rows are saved again.
            choose(&mut rt, start, "ses-a").await;
            choose(&mut rt, start, "ses-cold").await;
            assert_eq!(place(&rt), left);
            let now = rt.state.session_snapshots.encode_disk_bytes_for_test();
            let now = String::from_utf8_lossy(&now);
            assert!(now.contains(TEXTS[1]));
            if matches!(change, UndoHere | UndoElsewhere) {
                assert!(!now.contains("cold user turn 34"));
                assert!(!rt.state.messages.iter().any(|row| row.id == "cold-34"));
            }
            drop(rt);

            let (mut rt, start) = restart(&backend, &disk).await;
            choose(&mut rt, start, "ses-cold").await;
            assert_same_place(&rt, &left);
        });
    }
}

/// A second undo, or a redo, lands while the read which follows the first is still awaited.
#[test]
fn a_change_during_the_read_after_an_undo_writes_no_row() {
    for second in [Some("cold-32"), None] {
        crate::platform::block_on(async {
            let gates = Gates::default();
            let (backend, _server, frames) = ux_fixture(gates.clone()).await;
            backend.attest_server().await.unwrap();
            let mut rt = open(&backend, None);
            let start = Instant::now();
            choose(&mut rt, start, "ses-cold").await;
            for _ in 0..3 {
                rt.wheel(700.0, 420.0, 120.0);
                rt.frame(1.0 / 60.0);
            }
            let left = read_higher(&mut rt, start).await;

            let (release, held) = bounded(1);
            *gates.window.lock().unwrap() = Some(held);
            for boundary in [Some("cold-34"), second] {
                undo(&gates, &frames, boundary).await;
                noted(&mut rt, start).await;
                run(&mut rt, start, 800, 0.0).await;
                file_without_messages(&rt);
            }
            *gates.window.lock().unwrap() = None;
            drop(release);
            read_again(&mut rt, start).await;
            assert_same_place(&rt, &left);
            let disk = file_without_messages(&rt);
            drop(rt);

            let (mut rt, start) = restart(&backend, &disk).await;
            choose(&mut rt, start, "ses-cold").await;
            assert_same_place(&rt, &left);
        });
    }
}

#[test]
fn a_place_on_a_message_undone_since_opens_at_the_end() {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (backend, _server, frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let mut rt = open(&backend, None);
        let start = Instant::now();
        choose(&mut rt, start, "ses-cold").await;
        let left = read_higher(&mut rt, start).await;
        assert!(left.0.as_str() > "cold-10", "the undo must cover {left:?}");

        // Closed before anything else is read: the file holds the place, which is now undone.
        let (_release, held) = bounded::<()>(1);
        *gates.window.lock().unwrap() = Some(held);
        undo(&gates, &frames, Some("cold-10")).await;
        noted(&mut rt, start).await;
        run(&mut rt, start, 800, 0.0).await;
        let disk = file_without_messages(&rt);
        assert!(String::from_utf8_lossy(&disk).contains(&left.0));
        drop(rt);
        *gates.window.lock().unwrap() = None;

        let (mut rt, start) = restart(&backend, &disk).await;
        rt.update(|s, tx| super::super::choose(s, "ses-cold".into(), tx));
        pump_until(&mut rt, start, "the end was not shown", |s| {
            assert!(
                !s.messages
                    .iter()
                    .any(|row| row.id.as_str() >= "cold-10" && row.id.starts_with("cold-")),
                "an undone message was shown"
            );
            s.messages.iter().any(|row| row.id == "cold-09")
        })
        .await;
        run(&mut rt, start, 800, 0.0).await;
        assert!(!rt.state.history_error);
        assert_eq!(rt.scroll_at_bottom("history"), Some(true));
    });
}

#[test]
fn a_connection_lost_after_an_undo_does_not_stop_the_place_being_kept() {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (backend, _server, frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let mut rt = open(&backend, None);
        let start = Instant::now();
        choose(&mut rt, start, "ses-cold").await;
        undo(&gates, &frames, Some("cold-34")).await;
        noted(&mut rt, start).await;
        read_again(&mut rt, start).await;
        for status in ["connecting", "connected"] {
            let frame = json!({"type": "instance.eventStatus", "instanceId": "owned",
                "status": status});
            frames.send(frame).await.unwrap();
            run(&mut rt, start, 500, 0.0).await;
        }
        read_again(&mut rt, start).await;
        let left = read_higher(&mut rt, start).await;
        let disk = file_without_messages(&rt);
        drop(rt);

        let (mut rt, start) = restart(&backend, &disk).await;
        choose(&mut rt, start, "ses-cold").await;
        assert_same_place(&rt, &left);
    });
}

/// The server loses OpenCode: what happens until `find_opencode` is never announced.
pub(super) async fn lose_opencode(rt: &mut Runtime<State>, start: Instant, frames: &Sender<Value>) {
    frames.send(status("disconnected")).await.unwrap();
    pump_until(rt, start, "not disconnected", |s| {
        !s.conversation_stream_connected
    })
    .await;
}

async fn find_opencode(frames: &Sender<Value>) {
    frames.send(status("connected")).await.unwrap();
    let connected = native("server.connected", json!({}));
    frames.send(connected).await.unwrap();
}

pub(super) fn status(status: &str) -> Value {
    json!({"type": "instance.eventStatus", "instanceId": "owned", "status": status})
}

/// Another window undoes while the server has lost OpenCode: the event is never received, and the
/// read which follows the reconnection stands for it.
fn undo_missed_while_disconnected(older_page: bool, boundary: &str) {
    crate::platform::block_on(async {
        let gates = Gates::default();
        gates.paged.store(true, SeqCst);
        let (backend, _server, frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let mut rt = open(&backend, None);
        let start = Instant::now();
        choose(&mut rt, start, "ses-a").await;
        // The file holds the last messages, `cold-24` on.
        choose(&mut rt, start, "ses-cold").await;
        if older_page {
            choose(&mut rt, start, "ses-a").await;
            open_result(&mut rt, start, &backend).await;
        }
        let undone = |disk: &[u8]| {
            let saved = String::from_utf8_lossy(disk);
            let from: usize = boundary[5..].parse().unwrap();
            (from..36).any(|i| TEXTS.iter().any(|t| saved.contains(&format!("{t} {i:02}"))))
        };
        let written = rt.state.session_snapshots.encode_disk_bytes_for_test();
        let changes = rt.state.session_snapshots.disk_changes();
        assert!(undone(&written));

        lose_opencode(&mut rt, start, &frames).await;
        let reverted = ("ses-cold".into(), boundary.into());
        gates.reverted.lock().unwrap().extend([reverted]);
        // On the older page, which nothing else reads again, the read also fails at first.
        let refused = if older_page { usize::MAX } else { 0 };
        gates.refused_records.store(refused, SeqCst);
        find_opencode(&frames).await;
        run(&mut rt, start, 1000, 0.0).await;
        gates.refused_records.store(0, SeqCst);
        pump_until(&mut rt, start, "the undo was not read", |s| {
            s.transcript_display.messages.confirmed_revert() == Some(boundary)
        })
        .await;

        let rows = rt
            .state
            .transcript_display
            .messages
            .visible(&rt.state.messages);
        assert!(rows.iter().all(|row| row.id.as_str() < boundary));
        // The file changes only if a write is owed.
        assert!(
            rt.state.session_snapshots.disk_changes() > changes,
            "the file was not rewritten"
        );
        assert!(!undone(
            &rt.state.session_snapshots.encode_disk_bytes_for_test()
        ));
    });
}

#[test]
fn an_undo_missed_while_disconnected_leaves_no_row_in_the_file() {
    undo_missed_while_disconnected(false, "cold-30");
}

#[test]
fn an_undo_missed_while_disconnected_leaves_an_older_page_once_read_again() {
    undo_missed_while_disconnected(true, "cold-10");
}

/// An undo committed while disconnected leaves the boundary as it was: only reading again shows it.
/// The current page is read on every reconnection, an older one once too, and stays if it cannot be.
/// `connected` and OpenCode's hello announce one connection: one read, however slow the server is.
#[test]
fn an_undo_committed_while_disconnected_is_read_again_once() {
    for (older_page, unreadable, slow, from, last) in [
        (true, false, false, "cold-10", "cold-09"),
        (true, false, true, "cold-10", "cold-09"),
        (true, true, false, "cold-10", "cold-15"),
        (false, false, false, "cold-30", "cold-29"),
        (false, false, true, "cold-30", "cold-29"),
    ] {
        crate::platform::block_on(async {
            let gates = Gates::default();
            gates.paged.store(true, SeqCst);
            let (backend, _server, frames) = ux_fixture(gates.clone()).await;
            backend.attest_server().await.unwrap();
            let mut rt = open(&backend, None);
            let start = Instant::now();
            choose(&mut rt, start, "ses-a").await;
            choose(&mut rt, start, "ses-cold").await;
            if older_page {
                choose(&mut rt, start, "ses-a").await;
                open_result(&mut rt, start, &backend).await;
            }
            run(&mut rt, start, 1500, 0.0).await;
            let left = older_page.then(|| place(&rt));

            lose_opencode(&mut rt, start, &frames).await;
            *gates.committed.lock().unwrap() = Some(from.into());
            gates.unreadable_around.store(unreadable, SeqCst);
            let (release, held) = bounded::<()>(1);
            if slow {
                *gates.window.lock().unwrap() = Some(held);
            }
            let mut release = Some(release);
            let since = Instant::now();
            find_opencode(&frames).await;
            // Long enough, before and after a slow answer, to see a read too many.
            while since.elapsed().as_secs() < 5 {
                if since.elapsed().as_secs() >= 2 && release.take().is_some() {
                    *gates.window.lock().unwrap() = None;
                }
                run(&mut rt, start, 1, 0.0).await;
                let rows = rt
                    .state
                    .transcript_display
                    .messages
                    .visible(&rt.state.messages);
                assert!(rows.len() >= 6, "the page blinked");
                if let Some(left) = &left {
                    assert_same_place(&rt, left);
                }
            }
            assert_eq!(gates.count_after("window", since), 1);
            let rows = rt
                .state
                .transcript_display
                .messages
                .visible(&rt.state.messages);
            assert_eq!(rows.last().map(|row| row.id.as_str()), Some(last));
        });
    }
}

/// The hello may come after the read which did not wait for it any longer: it still has the page
/// read again, so a change made in between, which nothing else announces, is shown.
#[test]
fn a_change_made_between_connected_and_the_hello_is_shown() {
    crate::platform::block_on(async {
        let gates = Gates::default();
        gates.paged.store(true, SeqCst);
        let (backend, _server, frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let mut rt = open(&backend, None);
        let start = Instant::now();
        choose(&mut rt, start, "ses-cold").await;
        run(&mut rt, start, 1500, 0.0).await;

        lose_opencode(&mut rt, start, &frames).await;
        let since = Instant::now();
        frames.send(status("connected")).await.unwrap();
        run(&mut rt, start, 1500, 0.0).await;
        // With no hello in sight, the read leaves by itself.
        assert!(gates.count_after("window", since) > 0);
        assert!(shows(&rt.state, "cold-30"), "read before the change");

        *gates.committed.lock().unwrap() = Some("cold-30".into());
        let hello = native("server.connected", json!({}));
        frames.send(hello).await.unwrap();
        pump_until(&mut rt, start, "the change was not shown", |s| {
            !shows(s, "cold-30")
        })
        .await;
        assert!(shows(&rt.state, "cold-29"));
    });
}
