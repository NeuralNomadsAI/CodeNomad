//! Where the reader stops is still recorded once the history changed under them.
use super::reading_position::{assert_same_place, choose, open, place, pump_until, run};
use super::{Gates, bounded, ux_fixture};
use rune::TextEdit;
use serde_json::{Value, json};
use std::time::Instant;

const UNDONE: &str = "cold user turn 34";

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

fn staged() -> Value {
    native(
        "session.revert.staged",
        json!({"sessionID": "ses-cold", "revert": {"messageID": "cold-34"}}),
    )
}

#[test]
fn a_place_read_after_the_history_changed_survives_a_restart() {
    use Change::*;
    for change in [UndoHere, UndoElsewhere, Redo, Committed, Cleanup] {
        eprintln!("case {change:?}");
        crate::platform::block_on(async {
            let gates = Gates::default();
            let (backend, _server, frames) = ux_fixture(gates.clone()).await;
            backend.attest_server().await.unwrap();
            let mut rt = open(&backend, None);
            let start = Instant::now();
            choose(&mut rt, start, "ses-cold").await;

            let undo = || {
                gates
                    .reverted
                    .lock()
                    .unwrap()
                    .insert("ses-cold".into(), "cold-34".into());
            };
            match change {
                UndoHere => {
                    rt.state.draft = TextEdit::new("/undo");
                    rt.update(|s, tx| crate::composer::send(s, tx, false));
                    pump_until(&mut rt, start, "not staged", |_| {
                        gates.reverted.lock().unwrap().contains_key("ses-cold")
                    })
                    .await;
                    frames.send(staged()).await.unwrap();
                }
                UndoElsewhere => {
                    undo();
                    frames.send(staged()).await.unwrap();
                }
                Redo => {
                    undo();
                    frames.send(staged()).await.unwrap();
                    run(&mut rt, start, 1500, 0.0).await;
                    gates.reverted.lock().unwrap().clear();
                    let cleared = json!({"sessionID": "ses-cold"});
                    let cleared = native("session.revert.cleared", cleared);
                    frames.send(cleared).await.unwrap();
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
            run(&mut rt, start, 2000, 0.0).await;
            let cut = matches!(change, UndoHere | UndoElsewhere);
            pump_until(&mut rt, start, "not read again", |s| {
                s.messages.iter().any(|row| row.id == "cold-34") != cut
                    && s.reader
                        .as_ref()
                        .is_some_and(|r| !r.is_resuming() && r.has_visible_window())
            })
            .await;
            for _ in 0..3 {
                rt.wheel(700.0, 420.0, 120.0);
                rt.frame(1.0 / 60.0);
            }
            run(&mut rt, start, 1200, 0.0).await;
            let left = place(&rt);

            // Closed while reading: nothing but what was recorded on the way.
            let disk = rt.state.session_snapshots.encode_disk_bytes_for_test();
            let saved = String::from_utf8_lossy(&disk);
            assert!(saved.contains("cold assistant reply 33"), "nothing saved");
            assert_eq!(saved.contains(UNDONE), !cut, "an undone message was saved");
            drop(rt);
            let mut rt = open(&backend, Some(&disk));
            let start = Instant::now();
            choose(&mut rt, start, "ses-a").await;
            choose(&mut rt, start, "ses-cold").await;
            assert_same_place(&rt, &left);
        });
    }
}

/// Already higher up when another window undoes, then closed without moving; and nothing from
/// before the undo is written while the read which follows it is awaited.
#[test]
fn a_place_held_through_an_undo_elsewhere_survives_a_restart() {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (backend, _server, frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let mut rt = open(&backend, None);
        let start = Instant::now();
        choose(&mut rt, start, "ses-cold").await;
        for _ in 0..6 {
            rt.wheel(700.0, 420.0, 120.0);
            rt.frame(1.0 / 60.0);
        }
        run(&mut rt, start, 1200, 0.0).await;
        let left = place(&rt);

        let (release, held) = bounded(1);
        *gates.window.lock().unwrap() = Some(held);
        gates
            .reverted
            .lock()
            .unwrap()
            .insert("ses-cold".into(), "cold-34".into());
        frames.send(staged()).await.unwrap();
        run(&mut rt, start, 1500, 0.0).await;
        let disk = rt.state.session_snapshots.encode_disk_bytes_for_test();
        let saved = String::from_utf8_lossy(&disk);
        assert!(!saved.contains("ses-cold"), "saved before the read");

        *gates.window.lock().unwrap() = None;
        drop(release);
        pump_until(&mut rt, start, "not read again", |s| {
            !s.messages.iter().any(|row| row.id == "cold-34")
                && s.reader
                    .as_ref()
                    .is_some_and(|r| !r.is_resuming() && r.has_visible_window())
        })
        .await;
        run(&mut rt, start, 1500, 0.0).await;
        assert_same_place(&rt, &left);

        let disk = rt.state.session_snapshots.encode_disk_bytes_for_test();
        assert!(!String::from_utf8_lossy(&disk).contains(UNDONE));
        drop(rt);
        let mut rt = open(&backend, Some(&disk));
        let start = Instant::now();
        choose(&mut rt, start, "ses-a").await;
        choose(&mut rt, start, "ses-cold").await;
        assert_same_place(&rt, &left);
    });
}
