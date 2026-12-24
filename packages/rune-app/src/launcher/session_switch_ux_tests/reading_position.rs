use super::{Gates, ux_fixture, ux_state};
use crate::{State, chat::reading::Bookmark};
use rune::{Env, Runtime};
use std::{
    sync::atomic::Ordering::SeqCst,
    time::{Duration, Instant},
};

fn open(backend: &super::Backend, disk: Option<&[u8]>) -> Runtime<State> {
    let (mut state, initial) = ux_state(backend);
    if let Some(bytes) = disk {
        state.session_snapshots.load_disk_bytes_for_test(bytes);
    }
    crate::git::connected_placed(&mut state, &initial, "root");
    crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
    Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0))
}

async fn pump_until(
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

/// The conversation is read from the server and at its place; then long enough for the place to
/// be recorded.
async fn settle(rt: &mut Runtime<State>, start: Instant, id: &str) {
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
    let until = Instant::now() + Duration::from_millis(800);
    pump_until(rt, start, "did not record", |_| Instant::now() >= until).await;
}

async fn choose(rt: &mut Runtime<State>, start: Instant, id: &str) {
    rt.update(|s, tx| super::super::choose(s, id.into(), tx));
    settle(rt, start, id).await;
}

/// Opens `ses-cold` on an older message, as "Open conversation" of a history search does.
async fn open_result(rt: &mut Runtime<State>, start: Instant, backend: &super::Backend) {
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

fn place(rt: &Runtime<State>) -> (String, f32) {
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

#[track_caller]
fn assert_same_place(rt: &Runtime<State>, saved: &(String, f32)) {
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
        rt.update(|s, tx| super::super::choose(s, "ses-cold".into(), tx));
        assert!(
            super::super::pending_warm_preview(&rt.state).is_none(),
            "the last messages must not be painted before the older page"
        );
        settle(&mut rt, start, "ses-cold").await;
        assert_same_place(&rt, &saved);

        // Closed while reading: nothing but what was recorded on the way.
        let disk = rt.state.session_snapshots.encode_disk_bytes_for_test();
        drop(rt);
        let mut rt = open(&backend, Some(&disk));
        let start = Instant::now();
        choose(&mut rt, start, "ses-a").await;
        choose(&mut rt, start, "ses-cold").await;
        assert_same_place(&rt, &saved);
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
