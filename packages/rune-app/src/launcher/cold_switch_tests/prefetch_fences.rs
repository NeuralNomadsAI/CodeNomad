use super::*;
use rune::{Env, Runtime};

#[test]
fn cached_empty_preview_clears_and_surfaces_error_when_live_read_fails() {
    crate::platform::block_on(async {
        let trace = Traces::default();
        let (backend, _server, _frames) = fixture(trace.clone(), None).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = fixture_state(&backend, true);
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();
        let pump = |rt: &mut Runtime<State>| {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            rt.frame(1.0 / 60.0);
        };
        for id in ["ses-empty", "ses-a"] {
            rt.update(|s, tx| super::super::choose(s, id.into(), tx));
            let deadline = Instant::now() + Duration::from_secs(20);
            while crate::workspace::active_session(&rt.state) != Some(id)
                || rt
                    .state
                    .reader
                    .as_ref()
                    .is_none_or(|reader| !reader.has_visible_window())
            {
                pump(&mut rt);
                assert!(Instant::now() < deadline, "could not settle {id}");
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        }
        // Returning to ses-empty with a failing live read must keep sends blocked during the
        // provisional cached empty preview, then clear the preview and surface the read error.
        trace.2.store(2, std::sync::atomic::Ordering::SeqCst);
        rt.update(|s, tx| super::super::choose(s, "ses-empty".into(), tx));
        let mut saw_cached_empty = false;
        let deadline = Instant::now() + Duration::from_secs(20);
        while !rt.state.history_error {
            pump(&mut rt);
            if let Some(reader) = rt.state.reader.as_ref()
                && reader.has_empty_preview()
            {
                saw_cached_empty = true;
                assert!(reader.provisional());
                assert!(reader.blocks_send());
            }
            assert!(
                Instant::now() < deadline,
                "ses-empty failed read never surfaced"
            );
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        assert!(
            saw_cached_empty,
            "cached empty preview should paint before live read fails"
        );
        assert!(
            !rt.state
                .reader
                .as_ref()
                .is_some_and(crate::chat::reader::Reader::has_empty_preview)
        );
        assert!(
            rt.state
                .reader
                .as_ref()
                .is_some_and(crate::chat::reader::Reader::can_retry)
        );
    });
}

#[test]
fn revoked_window_watch_from_step_started_rejects_stale_empty_prefetch() {
    crate::platform::block_on(async {
        let trace = Traces::default();
        let (backend, _server, frames) = fixture(trace.clone(), None).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = fixture_state(&backend, true);
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();
        let pump = |rt: &mut Runtime<State>| {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            rt.frame(1.0 / 60.0);
        };
        // Settle ses-a so the shared SSE hub is open and observing live events.
        rt.update(|s, tx| super::super::choose(s, "ses-a".into(), tx));
        let deadline = Instant::now() + Duration::from_secs(20);
        while crate::workspace::active_session(&rt.state) != Some("ses-a")
            || rt
                .state
                .reader
                .as_ref()
                .is_none_or(|reader| !reader.has_visible_window())
        {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "could not settle ses-a");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        let target = Backend {
            workspace: "owned".into(),
            session: "ses-empty".into(),
            ..backend.clone()
        };
        let window_fence = target.history_fence().prefetched_window_fence();
        assert!(window_fence.preview_current());
        let _ = frames
            .send(json!({
                "type": "instance.event",
                "instanceId": "owned",
                "event": {
                    "type": "session.step.started",
                    "data": { "sessionID": "ses-empty" }
                }
            }))
            .await;
        let deadline = Instant::now() + Duration::from_secs(3);
        while window_fence.preview_current() {
            pump(&mut rt);
            assert!(
                Instant::now() < deadline,
                "session.step.started must revoke WindowFence::preview_current"
            );
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        // History revision itself stayed unchanged, proving preview_current catches live-watch revocations.
        assert!(window_fence.boundary().is_current());

        // Selecting the session afterwards settles on an authoritative window, not the revoked preview.
        rt.update(|s, tx| super::super::choose(s, "ses-empty".into(), tx));
        let deadline = Instant::now() + Duration::from_secs(20);
        while crate::workspace::active_session(&rt.state) != Some("ses-empty")
            || rt
                .state
                .reader
                .as_ref()
                .is_none_or(|reader| reader.provisional() || !reader.has_visible_window())
        {
            pump(&mut rt);
            assert!(
                Instant::now() < deadline,
                "ses-empty must settle on its authoritative window after the revoked prefetch"
            );
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    });
}

#[test]
fn blocked_unavailable_prefetch_does_not_repeat_cold_latest_window() {
    crate::platform::block_on(async {
        let trace = Traces::default();
        let (backend, _server, _frames) = fixture(trace.clone(), None).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = fixture_state(&backend, true);
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();
        let pump = |rt: &mut Runtime<State>| {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            rt.frame(1.0 / 60.0);
        };
        // Settle ses-a first so the shared SSE hub is open and prefetch uses an observed fence.
        rt.update(|s, tx| super::super::choose(s, "ses-a".into(), tx));
        let deadline = Instant::now() + Duration::from_secs(20);
        while crate::workspace::active_session(&rt.state) != Some("ses-a")
            || rt
                .state
                .reader
                .as_ref()
                .is_none_or(|reader| !reader.has_visible_window())
        {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "could not settle ses-a");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }

        trace.2.store(3, std::sync::atomic::Ordering::SeqCst);
        let switched = Instant::now();
        rt.update(|s, tx| super::super::choose(s, "ses-empty".into(), tx));
        let deadline = Instant::now() + Duration::from_secs(20);
        while !rt.state.history_error {
            pump(&mut rt);
            assert!(
                Instant::now() < deadline,
                "blocked/unavailable prefetch never surfaced history_error"
            );
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        assert_eq!(
            trace.count_after("window", switched),
            1 + 4,
            "the prefetch must be the initial attempt, followed by four retries"
        );
        assert!(
            rt.state
                .reader
                .as_ref()
                .is_some_and(crate::chat::reader::Reader::can_retry)
        );
    });
}
