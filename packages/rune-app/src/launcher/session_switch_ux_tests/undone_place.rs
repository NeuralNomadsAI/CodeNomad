//! Once the history changed under the reader, only where it reads is kept until the conversation
//! is opened again.
use super::reading_position::{assert_same_place, choose, open, place, pump_until, run};
use super::{Gates, bounded, ux_fixture};
use crate::State;
use codenomad_client::Sender;
use rune::{Runtime, TextEdit};
use serde_json::{Value, json};
use std::time::Instant;

const TEXTS: [&str; 2] = ["cold user turn", "cold assistant reply"];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Change {
    UndoHere,
    UndoElsewhere,
    Redo,
    Committed,
    Cleanup,
}

fn native(kind: &str, data: Value) -> Value {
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
