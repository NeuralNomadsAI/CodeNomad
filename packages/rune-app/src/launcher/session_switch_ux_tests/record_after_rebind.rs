//! The reading place stays recorded however the conversation on screen was bound.
//! It is read back from the file actually written.
use super::after_a_turn::{open, store};
use super::reading_position::{assert_same_place, choose, place, pump_until, run};
use super::{Gates, ux_fixture};
use crate::{Phase, State, chat::session_cache::FILE};
use rune::Runtime;
use serde_json::json;
use std::time::Instant;

#[derive(Clone, Copy, Debug)]
enum Bound {
    /// The server announces a move of the conversation, which stays in its folder.
    Announced,
    /// The server announces that it went to another worktree.
    Moved,
    /// This application moved it to another worktree.
    MovedHere,
    /// History navigation opens it.
    Back,
    /// An announced move, with an undo staged meanwhile.
    Undone,
}

fn read_again(s: &State) -> bool {
    s.phase == Phase::Ready
        && !crate::launcher::selection_pending(s)
        && s.reader.as_ref().is_some_and(|reader| {
            !reader.provisional()
                && !reader.is_resuming()
                && !reader.has_pending_scroll()
                && reader.has_visible_window()
        })
}

async fn read_higher(rt: &mut Runtime<State>, start: Instant) {
    for _ in 0..3 {
        rt.wheel(700.0, 420.0, 180.0);
        run(rt, start, 100, 0.0).await;
    }
    // Long enough for the position to be recorded.
    run(rt, start, 1_200, 0.0).await;
}

/// Opens `ses-cold` above its end, binds it again, reads higher if `scrolls`, closes, and opens
/// it from the file.
fn reopens_where_left(bound: Bound, scrolls: bool) {
    let gates = Gates::default();
    let (backend, _server, frames, store) = crate::platform::block_on(async {
        let (backend, server, frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        (backend, server, frames, store().await)
    });
    let start = Instant::now();
    let mut rt = open(&backend, &store, None);
    let left = crate::platform::block_on(async {
        choose(&mut rt, start, "ses-cold").await;
        read_higher(&mut rt, start).await;
        let since = Instant::now();
        if matches!(bound, Bound::Moved | Bound::MovedHere) {
            gates.relocated.lock().unwrap().insert("ses-cold".into());
        }
        if matches!(bound, Bound::Undone) {
            let mut reverted = gates.reverted.lock().unwrap();
            reverted.insert("ses-cold".into(), "cold-34".into());
        }
        match bound {
            Bound::Announced | Bound::Moved | Bound::Undone => {
                let frame = json!({"type": "instance.event", "instanceId": "owned",
                    "event": {"type": "session.moved", "data": {"sessionID": "ses-cold"}}});
                frames.send(frame).await.unwrap();
            }
            Bound::MovedHere => {
                let project = rt.state.screen.launcher().unwrap().project.clone().unwrap();
                let (moved, session, slug) = backend
                    .bind_session_placed(&project, "ses-cold", false)
                    .await
                    .unwrap();
                rt.update(|s, tx| {
                    let title = session.title;
                    crate::launcher::bind_for_test(s, moved, title, None, &slug, tx);
                });
            }
            Bound::Back => {
                choose(&mut rt, start, "ses-a").await;
                rt.update(|s, _| super::super::visit(s, true));
            }
        }
        pump_until(&mut rt, start, "not read again", |s| {
            crate::workspace::active_session(s) == Some("ses-cold")
                && gates.count_after("placement", since) > 0
                && read_again(s)
        })
        .await;
        run(&mut rt, start, 1_200, 0.0).await;
        if scrolls {
            read_higher(&mut rt, start).await;
        }
        place(&rt)
    });
    // Closing waits for the write, outside the runtime.
    rt.update(|s, tx| crate::workspace::finish(s, tx));
    drop(rt);

    crate::platform::block_on(async {
        let bytes = store.load_startup_cache(FILE, 1 << 20).await.unwrap();
        let disk = String::from_utf8(bytes.unwrap_or_default()).unwrap();
        if matches!(bound, Bound::Undone) {
            assert!(disk.contains("cold user turn 32"), "no row saved: {disk}");
            assert!(!disk.contains("cold user turn 34"), "undone: {disk}");
        }
        let mut rt = open(&backend, &store, Some(&disk));
        let start = Instant::now();
        choose(&mut rt, start, "ses-a").await;
        choose(&mut rt, start, "ses-cold").await;
        assert_same_place(&rt, &left);
    });
}

#[test]
fn a_scroll_after_an_announced_move_is_recorded() {
    reopens_where_left(Bound::Announced, true);
}

#[test]
fn a_move_out_of_the_project_retires_the_reader_and_keeps_its_draft() {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (backend, _server, frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let mut rt = super::reading_position::open(&backend, None);
        let start = Instant::now();
        for announced in [false, true] {
            choose(&mut rt, start, "ses-cold").await;
            rt.state.draft = rune::TextEdit::new("keep this");
            gates.moved.lock().unwrap().insert("ses-cold".into());
            if announced {
                let event = json!({"type": "session.moved",
                    "data": {"sessionID": "ses-cold", "location": {"directory": "/other"}}});
                let frame =
                    json!({"type": "instance.event", "instanceId": "owned", "event": event});
                frames.send(frame).await.unwrap();
            } else {
                rt.update(|s, tx| crate::launcher::reload_session(s, "ses-cold".into(), tx));
            }
            pump_until(&mut rt, start, "session still active", |s| {
                crate::workspace::active_session(s).is_none()
            })
            .await;
            assert!(rt.state.messages.is_empty());
            assert!(rt.state.screen.launcher().unwrap().error.is_none());
            let saved = crate::workspace::fixture_drafts(&rt.state, "/private");
            assert!(saved.contains(&("ses-cold".into(), "keep this".into())));
            gates.moved.lock().unwrap().clear();
        }
        choose(&mut rt, start, "ses-cold").await;
        assert_eq!(rt.state.draft.text, "keep this");
    });
}

#[test]
fn closing_right_after_an_announced_move_keeps_the_place() {
    reopens_where_left(Bound::Announced, false);
}

#[test]
fn a_scroll_after_a_move_to_another_worktree_is_recorded() {
    reopens_where_left(Bound::Moved, true);
}

#[test]
fn a_scroll_after_a_move_made_here_is_recorded() {
    reopens_where_left(Bound::MovedHere, true);
}

#[test]
fn a_scroll_after_going_back_is_recorded() {
    reopens_where_left(Bound::Back, true);
}

#[test]
fn an_undone_message_is_not_written_after_a_move() {
    reopens_where_left(Bound::Undone, true);
}
