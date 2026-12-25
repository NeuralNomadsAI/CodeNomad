//! A change of history takes the saved rows of a conversation, never where it was read.
//! Both are read back from the file actually written.
use super::reading_position::{assert_same_place, choose, place, pump_until, run};
use super::{Gates, ux_fixture, ux_state};
use crate::{State, chat::session_cache::FILE, platform::storage::Store};
use codenomad_client::Sender;
use rune::{Env, Runtime, TextEdit};
use serde_json::{Value, json};
use std::time::Instant;

pub(super) fn open(backend: &super::Backend, store: &Store, disk: Option<&str>) -> Runtime<State> {
    let (mut state, initial) = ux_state(backend);
    state
        .workspace
        .as_mut()
        .unwrap()
        .fixture_store(store.clone());
    if let Some(disk) = disk {
        state
            .session_snapshots
            .load_disk_bytes_for_test(disk.as_bytes());
    }
    crate::git::connected_placed(&mut state, &initial, "root");
    crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
    Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0))
}

pub(super) async fn store() -> Store {
    let profile = std::env::temp_dir().join(codenomad_client::http::client_id().unwrap());
    std::fs::create_dir(&profile).unwrap();
    Store::open(profile.join("rune")).await.unwrap()
}

/// Waits until the file holds `ses-cold` read at `left`, with its rows or without.
async fn written(
    rt: &mut Runtime<State>,
    start: Instant,
    store: &Store,
    left: &(String, f32),
    rows: bool,
) -> String {
    let deadline = Instant::now() + super::SETTLE_DEADLINE;
    loop {
        run(rt, start, 50, 0.0).await;
        let bytes = store.load_startup_cache(FILE, 1 << 20).await.unwrap();
        let text = String::from_utf8(bytes.unwrap_or_default()).unwrap();
        let entries: Vec<Vec<Value>> = serde_json::from_str(&text).unwrap_or_default();
        if entries.iter().any(|entry| {
            entry[2] == "ses-cold"
                && entry[8][0] == left.0.as_str()
                && entry[5].as_array().unwrap().is_empty() != rows
        }) {
            return text;
        }
        assert!(Instant::now() < deadline, "rows={rows} not written: {text}");
    }
}

fn read_higher(rt: &mut Runtime<State>, notches: usize) {
    for _ in 0..notches {
        rt.wheel(700.0, 420.0, 120.0);
        rt.frame(1.0 / 60.0);
    }
}

/// The server takes `id` into the history of `ses-cold`.
async fn deliver(frames: &Sender<Value>, id: &str, text: &str) {
    let enqueued = json!({"sessionID": "ses-cold", "inboxID": id, "item": {"id": id,
        "type": "user", "delivery": "steer", "payload": {"text": text}}});
    let delivered = json!({"sessionID": "ses-cold", "inboxID": id});
    for (kind, data) in [
        ("session.inbox.enqueued", enqueued),
        ("session.inbox.delivered", delivered),
    ] {
        send(frames, kind, data).await;
    }
}

async fn send(frames: &Sender<Value>, kind: &str, data: Value) {
    let frame = json!({"type": "instance.event", "instanceId": "owned",
        "event": {"type": kind, "created": 1_700_000_200_000u64, "data": data}});
    frames.send(frame).await.unwrap();
}

fn undo_on_server(gates: &Gates) {
    let mut reverted = gates.reverted.lock().unwrap();
    reverted.insert("ses-cold".into(), "cold-34".into());
}

/// What happens to `ses-cold` while it is not on screen.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Away {
    Turn,
    Undo,
    /// While the application is closed.
    UndoUnseen,
}

#[test]
fn a_place_outlives_a_change_made_off_screen() {
    for away in [Away::Turn, Away::Undo, Away::UndoUnseen] {
        eprintln!("case {away:?}");
        crate::platform::block_on(async {
            let gates = Gates::default();
            let (backend, _server, frames) = ux_fixture(gates.clone()).await;
            backend.attest_server().await.unwrap();
            let store = store().await;
            let mut rt = open(&backend, &store, None);
            let start = Instant::now();
            choose(&mut rt, start, "ses-cold").await;
            read_higher(&mut rt, 6);
            run(&mut rt, start, 1200, 0.0).await;
            let left = place(&rt);
            choose(&mut rt, start, "ses-a").await;
            let mut disk = written(&mut rt, start, &store, &left, true).await;

            match away {
                Away::Turn => deliver(&frames, "msg-other", "elsewhere").await,
                Away::Undo => {
                    undo_on_server(&gates);
                    let data = json!({"sessionID": "ses-cold",
                        "revert": {"messageID": "cold-34"}});
                    send(&frames, "session.revert.staged", data).await;
                }
                Away::UndoUnseen => {
                    drop(rt);
                    undo_on_server(&gates);
                    rt = open(&backend, &store, Some(&disk));
                    choose(&mut rt, start, "ses-a").await;
                }
            }
            if away != Away::UndoUnseen {
                disk = written(&mut rt, start, &store, &left, false).await;
                assert!(!disk.contains("cold user turn"), "rows left: {disk}");
            }
            choose(&mut rt, start, "ses-cold").await;
            assert_same_place(&rt, &left);
        });
    }
}

#[test]
fn a_place_read_after_a_new_turn_comes_back() {
    for sent_here in [true, false] {
        eprintln!("case sent_here={sent_here}");
        crate::platform::block_on(async {
            let gates = Gates::default();
            let (backend, _server, frames) = ux_fixture(gates.clone()).await;
            backend.attest_server().await.unwrap();
            let store = store().await;
            let mut rt = open(&backend, &store, None);
            let start = Instant::now();
            choose(&mut rt, start, "ses-cold").await;

            let text = "a new turn";
            let id = if sent_here {
                rt.state.draft = TextEdit::new(text);
                rt.update(|s, tx| crate::composer::send(s, tx, false));
                pump_until(&mut rt, start, "not posted", |_| {
                    !gates.turns.lock().unwrap().is_empty()
                })
                .await;
                let turns = gates.turns.lock().unwrap();
                turns[0].1["id"].as_str().unwrap().to_owned()
            } else {
                let row = json!({"id": "msg-other", "type": "user",
                    "time": {"created": 1_700_000_200_000u64}, "text": text});
                gates.turns.lock().unwrap().push(("ses-cold".into(), row));
                "msg-other".into()
            };
            deliver(&frames, &id, text).await;
            pump_until(&mut rt, start, "the turn is not shown", |s| {
                s.messages.iter().any(|row| row.id == id)
            })
            .await;
            run(&mut rt, start, 1500, 0.0).await;

            read_higher(&mut rt, 3);
            run(&mut rt, start, 1200, 0.0).await;
            let left = place(&rt);
            // Closed while reading: nothing but what was written on the way.
            let disk = written(&mut rt, start, &store, &left, false).await;

            choose(&mut rt, start, "ses-a").await;
            choose(&mut rt, start, "ses-cold").await;
            assert_same_place(&rt, &left);
            drop(rt);

            let mut rt = open(&backend, &store, Some(&disk));
            let start = Instant::now();
            choose(&mut rt, start, "ses-a").await;
            choose(&mut rt, start, "ses-cold").await;
            assert_same_place(&rt, &left);
        });
    }
}
