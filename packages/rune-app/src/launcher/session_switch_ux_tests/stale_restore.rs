//! A conversation restored under a placement proof outdated on arrival.
use super::after_a_turn::{open, store};
use super::reading_position::{choose, pump_until, run};
use super::reattach_fields::{on_local_server, restart};
use super::{Gates, ux_fixture};
use crate::{State, chat::reading::Bookmark};
use codenomad_client::Sender;
use rune::Runtime;
use serde_json::{Value, json};
use std::time::Instant;

enum Meanwhile {
    Nothing,
    /// The proof of the second read is outdated too.
    OutdatedAgain,
    Click,
    Deleted,
    Moved,
}

fn place(s: &State) -> Bookmark {
    let bounds = s.tool_diff_preferences.history_bounds.get();
    let reading = s.transcript_display.reading();
    reading.live_bookmark(bounds, s.history_detached)
}

fn placements(gates: &Gates, since: Instant) -> usize {
    gates.count_after("placement", since)
}

/// Restores `ses-cold`, read above its end, with `outdated` placement proofs.
fn restored(outdated: bool, meanwhile: Meanwhile) {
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
        run(&mut rt, start, 500, 0.0).await;
        for _ in 0..3 {
            rt.wheel(700.0, 420.0, 180.0);
            run(&mut rt, start, 100, 0.0).await;
        }
        run(&mut rt, start, 500, 0.0).await;
        place(&rt.state)
    });
    assert!(matches!(left, Bookmark::Message { .. }), "{left:?}");
    // Closing waits for the write, outside the runtime.
    rt.update(|s, tx| crate::workspace::finish(s, tx));
    drop(rt);

    crate::platform::block_on(async {
        // The next start: the file is read, then the saved tab opens its conversation.
        let mut rt = open(&backend, &store, None);
        run(&mut rt, start, 500, 0.0).await;
        let (release, gate) = codenomad_client::bounded(4);
        *gates.placement.lock().unwrap() = Some(gate);
        let since = Instant::now();
        restore(&mut rt);
        let asked = |_: &State| placements(&gates, since) == 1;
        pump_until(&mut rt, start, "placement asked", asked).await;
        // The listing read beside it refuses a folder which changes under it.
        run(&mut rt, start, 500, 0.0).await;
        if outdated {
            outdate(&mut rt, &backend, "owned", &frames, start).await;
        }
        release.send(()).await.unwrap();
        if outdated && !matches!(meanwhile, Meanwhile::Nothing) {
            let again = |_: &State| placements(&gates, since) == 2;
            pump_until(&mut rt, start, "placement asked again", again).await;
            match meanwhile {
                Meanwhile::Nothing => {}
                Meanwhile::OutdatedAgain => {
                    outdate(&mut rt, &backend, "owned", &frames, start).await;
                }
                Meanwhile::Click => {
                    rt.update(|s, tx| crate::launcher::choose(s, "ses-warm".into(), tx));
                }
                Meanwhile::Deleted => {
                    gates.deleted.lock().unwrap().insert("ses-cold".into());
                }
                Meanwhile::Moved => {
                    gates.moved.lock().unwrap().insert("ses-cold".into());
                }
            }
        }
        *gates.placement.lock().unwrap() = None;
        // Fails when the second read has not come yet: it then finds no gate.
        let _ = release.send(()).await;
        let opened = |s: &State| !crate::launcher::selection_pending(s);
        pump_until(&mut rt, start, "still opening", opened).await;
        // A folder change announced while the event stream opens has it read once more.
        let reads = placements(&gates, since);
        run(&mut rt, start, 1_500, 0.0).await;

        let shown = crate::workspace::active_session(&rt.state).map(str::to_owned);
        match meanwhile {
            Meanwhile::Nothing => {
                assert_eq!(shown.as_deref(), Some("ses-cold"));
                let back = |s: &State| place(s) == left;
                pump_until(&mut rt, start, "place not restored", back).await;
                assert_eq!(reads, 1 + usize::from(outdated));
                // The visit is recorded again.
                rt.wheel(700.0, 420.0, 180.0);
                run(&mut rt, start, 1_000, 0.0).await;
                let recorded = crate::chat::session_cache::place_recorded;
                pump_until(&mut rt, start, "visit not recorded", recorded).await;
            }
            Meanwhile::OutdatedAgain => {
                assert_eq!(reads, 2);
                assert_eq!(shown.as_deref(), Some("ses-cold"));
                assert_eq!(place(&rt.state), Bookmark::Latest);
                // Nothing proves its history: where it is read is not recorded.
                rt.wheel(700.0, 420.0, 180.0);
                run(&mut rt, start, 1_000, 0.0).await;
                assert!(!crate::chat::session_cache::place_recorded(&rt.state));
            }
            Meanwhile::Click => assert_eq!(shown.as_deref(), Some("ses-warm")),
            Meanwhile::Deleted | Meanwhile::Moved => {
                assert_ne!(shown.as_deref(), Some("ses-cold"));
                let launcher = rt.state.screen.launcher().unwrap();
                assert_eq!(launcher.error, Some("sessionList.reload.error"));
            }
        }
    });
}

fn restore(rt: &mut Runtime<State>) {
    rt.update(|s, _| {
        let project = s.screen.launcher().unwrap().project.clone().unwrap();
        s.screen.launcher_mut().unwrap().server_id = Some("ux-switch-fixture".into());
        let saved = crate::workspace::Workspace {
            backend_id: Some("external".into()),
            server_id: Some("ux-switch-fixture".into()),
            folder: project.path.clone(),
            project_name: None,
            temporary: false,
            occurrence: 0,
            workspace_id: Some(project.id.clone()),
            active_session_id: Some("ses-cold".into()),
            drafts: Default::default(),
            attachment_drafts: Default::default(),
            attachment_parts: Default::default(),
            view: Default::default(),
        };
        crate::launcher::restore_opened(s, project, saved);
    });
}

/// The folder moves: every placement proof read before is outdated.
async fn outdate(
    rt: &mut Runtime<State>,
    backend: &super::Backend,
    workspace: &str,
    frames: &Sender<Value>,
    start: Instant,
) {
    let proof = super::Backend {
        workspace: workspace.into(),
        session: "ses-cold".into(),
        ..backend.clone()
    }
    .history_fence();
    let frame = json!({"type": "workspace.worktreesChanged", "workspaceId": workspace});
    // The closed window's event stream still takes some frames.
    let deadline = Instant::now() + super::SETTLE_DEADLINE;
    while proof.placement_current() {
        assert!(Instant::now() < deadline, "proof outdated");
        frames.send(frame.clone()).await.unwrap();
        run(rt, start, 200, 0.0).await;
    }
}

#[test]
fn a_current_proof_restores_the_place_in_one_read() {
    restored(false, Meanwhile::Nothing);
}

#[test]
fn a_restore_reply_before_the_file_still_opens_at_the_saved_message() {
    use super::reading_position;
    use crate::{chat::session_cache::FILE, files::test_http};
    use std::sync::atomic::Ordering::SeqCst;

    crate::platform::block_on(async {
        let gates = Gates::default();
        gates.paged.store(true, SeqCst);
        // Leave enough content below the target to place it at the top even on a tall screen.
        gates.around_to_end.store(true, SeqCst);
        let (backend, _server, _frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let mut visit = reading_position::open(&backend, None);
        reading_position::open_result(&mut visit, Instant::now(), &backend).await;
        let left = reading_position::place(&visit);
        let top = visit.presented("history").unwrap().0[1];
        let row = visit.presented(&left.0).unwrap_or_else(|| {
            panic!(
                "{left:?} is not shown: {}",
                reading_position::painted(&visit)
            )
        });
        let before = row.0[1] - top;
        assert!((before - left.1).abs() < 1.0, "{before} vs {left:?}");
        let bytes = visit.state.session_snapshots.encode_disk_bytes_for_test();
        drop(visit);
        let store = store().await;
        assert!(
            store
                .start_save_startup_cache(FILE, 1 << 20, move || bytes)
                .await
                .unwrap()
        );
        let mut rt = open(&backend, &store, None);
        // The server answers before the first frame starts the file read.
        let (wake, notify) = test_http::wake_signal();
        rt.state.screen.launcher_mut().unwrap().wake = wake;
        let start = Instant::now();
        restore(&mut rt);
        let reply = rt.state.screen.launcher().unwrap().result.as_ref().unwrap();
        test_http::settle_until(&notify, "restored project", || !reply.is_empty()).await;
        pump_until(&mut rt, start, "restored conversation", |s| {
            crate::workspace::active_session(s) == Some("ses-cold")
                && s.reader
                    .as_ref()
                    .is_some_and(|r| r.has_visible_window() && !r.defers_scroll())
                && crate::chat::session_cache::place_recorded(s)
        })
        .await;
        assert_eq!(gates.count_after("latest-cold", start), 0);
        let top = rt.presented("history").unwrap().0[1];
        let row = rt.presented(&left.0).unwrap().0;
        assert!((row[1] - top - before).abs() < 1.0, "{row:?} vs {before}");
    });
}

#[test]
fn an_outdated_proof_at_startup_still_restores_the_place() {
    restored(true, Meanwhile::Nothing);
}

#[test]
fn a_proof_outdated_twice_still_opens_the_conversation() {
    restored(true, Meanwhile::OutdatedAgain);
}

#[test]
fn a_click_during_the_second_read_wins() {
    restored(true, Meanwhile::Click);
}

#[test]
fn a_conversation_deleted_during_the_second_read_is_not_opened() {
    restored(true, Meanwhile::Deleted);
}

#[test]
fn a_conversation_moved_during_the_second_read_is_not_opened() {
    restored(true, Meanwhile::Moved);
}

/// A restarted server reopens the folder under the conversation on screen, which holds its place:
/// an outdated proof is not read again.
#[test]
fn a_reattachment_binds_the_conversation_on_screen_in_one_read() {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let mut local = on_local_server(gates.clone()).await;
        let (release, gate) = codenomad_client::bounded(4);
        *gates.placement.lock().unwrap() = Some(gate);
        let since = Instant::now();
        restart(&mut local, &gates, true).await;
        let (rt, start) = (&mut local.rt, local.start);
        let asked = |_: &State| placements(&gates, since) == 1;
        pump_until(rt, start, "placement asked", asked).await;
        run(rt, start, 500, 0.0).await;
        let launcher = rt.state.screen.launcher().unwrap();
        let connection = launcher.connection.clone().unwrap();
        outdate(rt, &connection, "reopened", &local.frames, start).await;
        *gates.placement.lock().unwrap() = None;
        release.send(()).await.unwrap();
        run(rt, start, 1_500, 0.0).await;

        let bound = rt.state.transcript_display.messages.backend().unwrap();
        assert_eq!(
            (bound.workspace.as_str(), bound.session.as_str()),
            ("reopened", "ses-warm")
        );
        assert_eq!(placements(&gates, since), 1);
    });
}
