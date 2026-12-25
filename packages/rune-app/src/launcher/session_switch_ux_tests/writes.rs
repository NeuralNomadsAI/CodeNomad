//! When the file of saved conversations is written: not while the view moves.
use super::after_a_turn::{open, store};
use super::reading_position::{choose, place, run};
use super::{Gates, ux_fixture};
use crate::{State, chat::session_cache::FILE, platform::storage::Store};
use rune::Runtime;
use serde_json::Value;
use std::time::Instant;

/// The message the file says `session` was read at.
async fn saved_at(store: &Store, session: &str) -> Option<String> {
    let bytes = store.load_startup_cache(FILE, 1 << 20).await.unwrap()?;
    let entries: Vec<Vec<Value>> = serde_json::from_slice(&bytes).unwrap_or_default();
    let entry = entries.into_iter().find(|entry| entry[2] == session)?;
    entry[8][0].as_str().map(str::to_owned)
}

fn writes(rt: &Runtime<State>) -> usize {
    rt.state.session_snapshots.disk_writes()
}

/// A hand on the wheel: a turn, then a pause.
async fn turns(rt: &mut Runtime<State>, start: Instant, count: usize, pause: u64) {
    for _ in 0..count {
        rt.wheel(700.0, 420.0, 120.0);
        run(rt, start, pause, 0.0).await;
    }
}

#[test]
fn the_file_waits_for_the_scrolling_to_stop() {
    let (mut rt, store, _server) = crate::platform::block_on(async {
        let (backend, server, _frames) = ux_fixture(Gates::default()).await;
        backend.attest_server().await.unwrap();
        let store = store().await;
        let mut rt = open(&backend, &store, None);
        let start = Instant::now();
        choose(&mut rt, start, "ses-cold").await;
        run(&mut rt, start, 1_000, 0.0).await;
        let before = writes(&rt);

        turns(&mut rt, start, 5, 900).await;
        assert_eq!(writes(&rt), before, "nothing is written between two turns");
        run(&mut rt, start, 2_000, 0.0).await;
        assert_eq!(writes(&rt), before + 1, "written once it stops");
        assert_eq!(saved_at(&store, "ses-cold").await, Some(place(&rt).0));

        // Leaving for a conversation which is scrolled at once does not wait.
        turns(&mut rt, start, 2, 700).await;
        let left = place(&rt).0;
        rt.update(|s, tx| super::super::choose(s, "ses-rich".into(), tx));
        run(&mut rt, start, 800, 0.0).await;
        turns(&mut rt, start, 3, 500).await;
        assert_eq!(saved_at(&store, "ses-cold").await, Some(left));

        // Text which is removed does not wait for the view to stop.
        rt.update(|s, _| {
            let workspace = s.transcript_display.scope().unwrap().1.to_owned();
            s.session_snapshots.remove_session(&workspace, "ses-cold");
        });
        turns(&mut rt, start, 1, 500).await;
        assert_eq!(saved_at(&store, "ses-cold").await, None);

        choose(&mut rt, start, "ses-cold").await;
        turns(&mut rt, start, 2, 100).await;
        (rt, store, server)
    });
    // Closed in the middle of a movement.
    let left = place(&rt).0;
    rt.update(|s, tx| crate::workspace::finish(s, tx));
    let saved = crate::platform::block_on(saved_at(&store, "ses-cold"));
    assert_eq!(saved, Some(left), "closing writes what is owed");
}
