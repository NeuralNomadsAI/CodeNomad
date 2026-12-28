//! The conversation read again after a lost connection is saved with its rows again.
//! They are read back from the file actually written, as a click paints them after a restart.
use super::after_a_turn::{open, store};
use super::reading_position::{assert_same_place, choose, open_result, place, pump_until, run};
use super::{Gates, ux_fixture};
use crate::{Phase, State, chat::session_cache::FILE, platform::storage::Store};
use codenomad_client::Sender;
use rune::Runtime;
use serde_json::{Value, json};
use std::{sync::atomic::Ordering::SeqCst, time::Instant};

/// The event stream ends and comes back, and the conversation is read again. `meanwhile` is what
/// the server does unheard.
async fn lose_the_connection(
    rt: &mut Runtime<State>,
    start: Instant,
    gates: &Gates,
    frames: &Sender<Value>,
    meanwhile: impl FnOnce(&Gates),
) {
    gates.down.store(true, SeqCst);
    frames.send(json!({})).await.unwrap();
    pump_until(rt, start, "not disconnected", |s| {
        !s.conversation_stream_connected
    })
    .await;
    meanwhile(gates);
    let since = Instant::now();
    gates.down.store(false, SeqCst);
    pump_until(rt, start, "not read again", |s| {
        gates.count_after("window", since) > 0
            && s.conversation_stream_connected
            && s.phase == Phase::Ready
            && s.reader
                .as_ref()
                .is_some_and(|reader| !reader.is_resuming() && !reader.provisional())
    })
    .await;
    run(rt, start, 1_500, 0.0).await;
}

/// Closes, and gives the file written.
fn close(mut rt: Runtime<State>, store: &Store) -> String {
    // Closing waits for the write, outside the runtime.
    rt.update(|s, tx| crate::workspace::finish(s, tx));
    drop(rt);
    crate::platform::block_on(async {
        let bytes = store.load_startup_cache(FILE, 1 << 20).await.unwrap();
        String::from_utf8(bytes.unwrap_or_default()).unwrap()
    })
}

/// The messages a click on `ses-cold` paints at once after a restart.
fn painted(backend: &super::Backend, store: &Store, disk: &str) -> String {
    crate::platform::block_on(async {
        let mut rt = open(backend, store, Some(disk));
        rt.update(|s, tx| super::super::choose(s, "ses-cold".into(), tx));
        let preview = crate::launcher::pending_warm_preview(&rt.state);
        preview.map_or(String::new(), |(snapshot, _)| {
            let bodies = snapshot.messages.iter().map(|row| row.body.as_str());
            bodies.collect::<Vec<_>>().join("\n")
        })
    })
}

#[test]
fn rows_read_again_after_a_lost_connection_are_painted_after_a_restart() {
    let gates = Gates::default();
    let (backend, _server, frames, store) = crate::platform::block_on(async {
        let (backend, server, frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        (backend, server, frames, store().await)
    });
    let mut rt = open(&backend, &store, None);
    crate::platform::block_on(async {
        let start = Instant::now();
        choose(&mut rt, start, "ses-cold").await;
        lose_the_connection(&mut rt, start, &gates, &frames, |_| {}).await;
        // Leaving for another conversation writes the file.
        choose(&mut rt, start, "ses-a").await;
    });
    let disk = close(rt, &store);
    let shown = painted(&backend, &store, &disk);
    assert!(shown.contains("cold user turn 34"), "painted: {shown:?}");
}

#[test]
fn a_message_removed_while_disconnected_is_neither_saved_nor_painted() {
    let gates = Gates::default();
    let (backend, _server, frames, store) = crate::platform::block_on(async {
        let (backend, server, frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        (backend, server, frames, store().await)
    });
    let mut rt = open(&backend, &store, None);
    crate::platform::block_on(async {
        let start = Instant::now();
        choose(&mut rt, start, "ses-cold").await;
        // An undo committed elsewhere: the history ends sooner and the record says nothing.
        lose_the_connection(&mut rt, start, &gates, &frames, |gates| {
            *gates.committed.lock().unwrap() = Some("cold-30".into());
        })
        .await;
    });
    let disk = close(rt, &store);
    assert!(!disk.contains("cold user turn 30"), "kept: {disk}");
    let shown = painted(&backend, &store, &disk);
    assert!(shown.contains("cold user turn 28"), "painted: {shown:?}");
    assert!(!shown.contains("cold user turn 30"), "painted: {shown:?}");
}

/// Undone while the application was closed: the record says nothing, so the older page read after
/// the restart does not prove the last messages read back from the file.
#[test]
fn an_older_page_read_after_a_restart_saves_no_message_from_the_file() {
    let gates = Gates::default();
    gates.paged.store(true, SeqCst);
    let (backend, _server, _frames, store) = crate::platform::block_on(async {
        let (backend, server, frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        (backend, server, frames, store().await)
    });
    let mut rt = open(&backend, &store, None);
    let left = crate::platform::block_on(async {
        let start = Instant::now();
        // The file holds the last messages, `cold-24` on.
        choose(&mut rt, start, "ses-cold").await;
        choose(&mut rt, start, "ses-a").await;
        open_result(&mut rt, start, &backend).await;
        run(&mut rt, start, 1_000, 0.0).await;
        place(&rt)
    });
    let disk = close(rt, &store);
    assert!(disk.contains("cold user turn 34"), "not saved: {disk}");

    *gates.committed.lock().unwrap() = Some("cold-30".into());
    let mut rt = open(&backend, &store, Some(&disk));
    crate::platform::block_on(async {
        choose(&mut rt, Instant::now(), "ses-cold").await;
        assert_same_place(&rt, &left);
    });
    let disk = close(rt, &store);
    assert!(!disk.contains("cold user turn 34"), "kept: {disk}");

    // The older page stays where it was read.
    let mut rt = open(&backend, &store, Some(&disk));
    crate::platform::block_on(async {
        choose(&mut rt, Instant::now(), "ses-cold").await;
        assert_same_place(&rt, &left);
    });
}

/// On an older page the last messages are not read again: the ones saved before are unproven.
#[test]
fn an_older_page_read_again_saves_no_message_read_before_the_connection_was_lost() {
    let gates = Gates::default();
    gates.paged.store(true, SeqCst);
    let (backend, _server, frames, store) = crate::platform::block_on(async {
        let (backend, server, frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        (backend, server, frames, store().await)
    });
    let mut rt = open(&backend, &store, None);
    let left = crate::platform::block_on(async {
        let start = Instant::now();
        // The file holds the last messages, `cold-24` on.
        choose(&mut rt, start, "ses-cold").await;
        choose(&mut rt, start, "ses-a").await;
        open_result(&mut rt, start, &backend).await;
        run(&mut rt, start, 1_000, 0.0).await;
        let left = place(&rt);
        lose_the_connection(&mut rt, start, &gates, &frames, |gates| {
            *gates.committed.lock().unwrap() = Some("cold-30".into());
        })
        .await;
        assert_same_place(&rt, &left);
        left
    });
    let disk = close(rt, &store);
    assert!(!disk.contains("cold user turn 30"), "kept: {disk}");
    assert!(disk.contains(&left.0), "place lost: {disk}");
}
