use super::super::bounded;
use super::{Gates, ux_fixture, ux_state};
use crate::State;
use rune::{Env, Runtime};
use serde_json::json;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

#[test]
fn cold_session_switch_shows_non_black_skeleton_streams_fast_tail_and_backfills_without_scroll_jump()
 {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (backend, _server, _frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = ux_state(&backend);
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();
        let pump = |rt: &mut Runtime<State>| {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            rt.frame(1.0 / 60.0);
        };

        // Settle ses-a first so SSE hub is active and initial preferences bootstrap has finished.
        rt.update(|s, tx| super::super::choose(s, "ses-a".into(), tx));
        let deadline = Instant::now() + Duration::from_secs(20);
        while crate::workspace::active_session(&rt.state) != Some("ses-a")
            || rt
                .state
                .reader
                .as_ref()
                .is_none_or(|reader| reader.provisional() || !reader.has_visible_window())
            || rt.find("history").is_none()
        {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "could not settle ses-a");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // Gate placement AND /session-history/window while /api/session/ses-cold/message responds fast.
        let (release_placement, placement_gate) = bounded(1);
        let (release_window, window_gate) = bounded(1);
        *gates.placement.lock().unwrap() = Some(placement_gate);
        *gates.window.lock().unwrap() = Some(window_gate);

        let switched = Instant::now();
        rt.update(|s, tx| super::super::choose(s, "ses-cold".into(), tx));
        assert_eq!(
            super::super::pending_selection(&rt.state).map(|(id, _)| id),
            Some("ses-cold")
        );
        assert!(super::super::pending_warm_preview(&rt.state).is_none());

        // Frame 0 (cold): non-black loading skeleton + composer shell paint immediately.
        rt.frame(1.0 / 60.0);
        let frame0_els = rt.elements();
        let frame0_keys: Vec<_> = frame0_els.iter().filter_map(|e| e.key.as_deref()).collect();
        assert!(
            rt.find("history-loading-skeleton").is_some(),
            "cold switch Frame 0 must paint the non-black loading skeleton (pending={:?}, warm={}, keys={frame0_keys:?})",
            super::super::pending_selection(&rt.state),
            super::super::pending_warm_preview(&rt.state).is_some(),
        );
        assert!(
            rt.find("pending-composer-shell").is_some(),
            "cold switch Frame 0 must paint the bottom composer chrome"
        );

        // Stage 1: release placement while /session-history/window remains gated.
        drop(release_placement);
        let deadline = Instant::now() + Duration::from_secs(20);
        while crate::workspace::active_session(&rt.state) != Some("ses-cold")
            || rt.state.messages.len() != codenomad_client::backend::FAST_TAIL_LIMIT
        {
            pump(&mut rt);
            assert!(
                Instant::now() < deadline,
                "Stage-1 fast tail did not land while /session-history/window was gated"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            rt.state.can_older,
            "fast tail must signal older messages exist"
        );
        let reader = rt.state.reader.as_ref().unwrap();
        assert!(reader.provisional());
        assert!(reader.blocks_send());
        assert_eq!(rt.state.messages.first().unwrap().id, "cold-24");
        assert_eq!(rt.state.messages.last().unwrap().id, "cold-35");
        rt.frame(1.0 / 60.0);
        assert!(
            rt.find("history-loading-skeleton").is_none(),
            "loading skeleton must disappear as soon as Stage-1 fast tail renders"
        );
        assert!(
            rt.accessibility_json()
                .to_string()
                .contains("cold assistant reply 35"),
            "Stage-1 fast tail must paint the bottom messages immediately"
        );
        assert_eq!(
            rt.scroll_at_bottom("history"),
            Some(true),
            "Stage-1 fast tail must start pinned to the bottom of the conversation"
        );

        let tail_ptrs: Vec<usize> = rt
            .state
            .messages
            .iter()
            .map(|row| Arc::as_ptr(row) as usize)
            .collect();

        // Stage 2: release /session-history/window (all 36 messages) and verify backfill above
        // without scroll jump and with Arc reuse on the 12 Stage-1 tail rows.
        drop(release_window);
        let deadline = Instant::now() + Duration::from_secs(20);
        while rt.state.messages.len() != 36
            || rt
                .state
                .reader
                .as_ref()
                .is_none_or(|reader| reader.provisional() || !reader.has_visible_window())
        {
            pump(&mut rt);
            assert!(
                Instant::now() < deadline,
                "Stage-2 window backfill did not settle"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(rt.state.messages.first().unwrap().id, "cold-00");
        assert_eq!(rt.state.messages.last().unwrap().id, "cold-35");
        let settled_tail_ptrs: Vec<usize> = rt.state.messages[24..]
            .iter()
            .map(|row| Arc::as_ptr(row) as usize)
            .collect();
        assert_eq!(
            settled_tail_ptrs, tail_ptrs,
            "Stage-2 backfill must reuse unchanged Stage-1 tail Arc<Message> rows"
        );
        assert_eq!(
            rt.scroll_at_bottom("history"),
            Some(true),
            "Stage-2 backfill of older rows above must keep the viewport pinned at bottom without jumping"
        );
        assert_eq!(
            gates.count_after("window", switched),
            1,
            "cold progressive load must still issue only one authoritative /session-history/window read"
        );
    });
}

#[test]
fn cold_stage2_backfill_preserves_manual_scroll_anchor_when_user_scrolls_up_during_fast_tail() {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (backend, _server, _frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = ux_state(&backend);
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();
        let pump = |rt: &mut Runtime<State>| {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            rt.frame(1.0 / 60.0);
        };

        rt.update(|s, tx| super::super::choose(s, "ses-a".into(), tx));
        let deadline = Instant::now() + Duration::from_secs(20);
        while crate::workspace::active_session(&rt.state) != Some("ses-a")
            || rt
                .state
                .reader
                .as_ref()
                .is_none_or(|reader| reader.provisional() || !reader.has_visible_window())
            || rt.find("history").is_none()
        {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "could not settle ses-a");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        let (release_window, window_gate) = bounded(1);
        *gates.window.lock().unwrap() = Some(window_gate);
        rt.update(|s, tx| super::super::choose(s, "ses-cold".into(), tx));
        let deadline = Instant::now() + Duration::from_secs(20);
        while crate::workspace::active_session(&rt.state) != Some("ses-cold")
            || rt.state.messages.len() != codenomad_client::backend::FAST_TAIL_LIMIT
        {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "Stage-1 fast tail did not land");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }

        // Scroll up inside Stage-1 fast tail before Stage-2 arrives.
        for _ in 0..6 {
            rt.wheel(700.0, 420.0, 160.0);
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(
            rt.scroll_at_bottom("history"),
            Some(false),
            "user scrolled up during Stage-1 fast tail"
        );
        let bounds = rt.state.tool_diff_preferences.history_bounds.get();
        let before_backfill = rt
            .state
            .transcript_display
            .reading()
            .live_bookmark(bounds, false);
        let crate::chat::reading::Bookmark::Message {
            id: anchor_id,
            offset: anchor_offset,
        } = before_backfill
        else {
            panic!(
                "expected mid-tail message anchor before Stage-2 backfill, got {before_backfill:?}"
            );
        };

        // Release Stage-2 full window (24 older messages prepended above the 12 tail messages).
        drop(release_window);
        let deadline = Instant::now() + Duration::from_secs(20);
        while rt.state.messages.len() != 36
            || rt
                .state
                .reader
                .as_ref()
                .is_none_or(|reader| reader.provisional() || !reader.has_visible_window())
        {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "Stage-2 backfill did not settle");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(
            rt.scroll_at_bottom("history"),
            Some(false),
            "Stage-2 backfill must not yank a scrolled-up user back to the bottom"
        );
        let after_backfill = rt
            .state
            .transcript_display
            .reading()
            .live_bookmark(bounds, false);
        match after_backfill {
            crate::chat::reading::Bookmark::Message { id, offset } => {
                assert_eq!(
                    id, anchor_id,
                    "Stage-2 backfill must preserve the anchored row ID"
                );
                assert!(
                    (offset - anchor_offset).abs() < 4.0,
                    "Stage-2 backfill must preserve anchored row offset ({anchor_offset} vs {offset})"
                );
            }
            other => panic!("expected preserved mid-tail anchor after backfill, got {other:?}"),
        }
    });
}

#[test]
fn cold_hot_streaming_session_keeps_fast_tail_preview_and_settles_without_livelock() {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (backend, _server, frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = ux_state(&backend);
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();
        let pump = |rt: &mut Runtime<State>| {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            rt.frame(1.0 / 60.0);
        };

        // Settle ses-a first so the shared SSE hub is open and observing live events.
        rt.update(|s, tx| super::super::choose(s, "ses-a".into(), tx));
        let deadline = Instant::now() + Duration::from_secs(20);
        while crate::workspace::active_session(&rt.state) != Some("ses-a")
            || rt
                .state
                .reader
                .as_ref()
                .is_none_or(|reader| reader.provisional() || !reader.has_visible_window())
        {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "could not settle ses-a");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // Gate placement and /session-history/window while ses-cold actively streams SSE deltas.
        let (release_placement, placement_gate) = bounded(1);
        let (release_window, window_gate) = bounded(1);
        *gates.placement.lock().unwrap() = Some(placement_gate);
        *gates.window.lock().unwrap() = Some(window_gate);

        rt.update(|s, tx| super::super::choose(s, "ses-cold".into(), tx));

        // Emit live streaming deltas on ses-cold while Stage-1 fast_tail is still in flight.
        for delta in ["live ", "streaming ", "tokens "] {
            let _ = frames
                .send(json!({
                    "type": "instance.event",
                    "instanceId": "owned",
                    "event": {
                        "type": "session.text.delta",
                        "data": {
                            "sessionID": "ses-cold",
                            "messageID": "cold-35",
                            "delta": delta
                        }
                    }
                }))
                .await;
        }
        pump(&mut rt);

        // Release placement: Stage-1 fast_tail must still land despite the live SSE deltas.
        drop(release_placement);
        let deadline = Instant::now() + Duration::from_secs(20);
        while crate::workspace::active_session(&rt.state) != Some("ses-cold")
            || rt.state.messages.len() != codenomad_client::backend::FAST_TAIL_LIMIT
        {
            pump(&mut rt);
            assert!(
                Instant::now() < deadline,
                "Stage-1 fast_tail must survive live streaming deltas while /session-history/window is gated"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // More live deltas while Stage-1 fast_tail is on screen must not expire it back to blank.
        for i in 0..4 {
            let _ = frames
                .send(json!({
                    "type": "instance.event",
                    "instanceId": "owned",
                    "event": {
                        "type": "session.text.delta",
                        "data": {
                            "sessionID": "ses-cold",
                            "messageID": "cold-35",
                            "delta": format!("chunk-{i} ")
                        }
                    }
                }))
                .await;
            tokio::time::sleep(Duration::from_millis(15)).await;
            pump(&mut rt);
            assert_eq!(
                rt.state.messages.len(),
                codenomad_client::backend::FAST_TAIL_LIMIT,
                "Stage-1 fast_tail must remain visible across live streaming deltas"
            );
        }

        // Release Stage-2 window while continuing to stream: the full 36-row authoritative
        // window must install without livelocking on in-flight deltas.
        drop(release_window);
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut tick = 0usize;
        while rt.state.messages.len() != 36
            || rt
                .state
                .reader
                .as_ref()
                .is_none_or(|reader| reader.provisional() || !reader.has_visible_window())
        {
            if tick % 3 == 0 {
                let _ = frames
                    .send(json!({
                        "type": "instance.event",
                        "instanceId": "owned",
                        "event": {
                            "type": "session.text.delta",
                            "data": {
                                "sessionID": "ses-cold",
                                "messageID": "cold-35",
                                "delta": "."
                            }
                        }
                    }))
                    .await;
            }
            tick += 1;
            pump(&mut rt);
            assert!(
                Instant::now() < deadline,
                "Stage-2 authoritative window must install on an actively streaming hot session"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
}

#[test]
fn unhydrated_disk_preview_upgrades_via_fast_tail_and_survives_live_sse_without_blank_flash() {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (backend, _server, frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = ux_state(&backend);
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();
        let pump = |rt: &mut Runtime<State>| {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            rt.frame(1.0 / 60.0);
        };

        // Visit ses-warm (24 rows) then ses-a so ses-warm has both warm and disk snapshots.
        for id in ["ses-warm", "ses-a"] {
            rt.update(|s, tx| super::super::choose(s, id.into(), tx));
            let deadline = Instant::now() + Duration::from_secs(20);
            while crate::workspace::active_session(&rt.state) != Some(id)
                || rt
                    .state
                    .reader
                    .as_ref()
                    .is_none_or(|reader| reader.provisional() || !reader.has_visible_window())
            {
                pump(&mut rt);
                assert!(Instant::now() < deadline, "could not settle {id}");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }

        // Evict warm snapshots under memory pressure, leaving only the unhydrated disk stub
        // (`parts: Vec::new()`, `hydrated: false`) for ses-warm.
        let freed = rt
            .state
            .session_snapshots
            .evict_warm_under_pressure(usize::MAX);
        assert!(
            freed > 0,
            "expected warm snapshot eviction to leave disk stub"
        );

        // Gate /session-history/window while switching back to ses-warm.
        let (release_window, window_gate) = bounded(1);
        *gates.window.lock().unwrap() = Some(window_gate);
        rt.update(|s, tx| super::super::choose(s, "ses-warm".into(), tx));

        // Stage-1 fast_tail must upgrade the unhydrated disk stub to rich rows (with parts!)
        // even while /session-history/window is gated.
        let deadline = Instant::now() + Duration::from_secs(20);
        while crate::workspace::active_session(&rt.state) != Some("ses-warm")
            || !rt
                .state
                .messages
                .iter()
                .any(|row| row.role == "assistant" && !row.parts.is_empty())
        {
            pump(&mut rt);
            assert!(
                Instant::now() < deadline,
                "fast_tail must upgrade unhydrated disk stub with hydrated assistant parts"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            !rt.state.reader.as_ref().unwrap().has_unhydrated_preview(),
            "fast_tail upgrade must clear unhydrated_preview"
        );

        // Emit live SSE deltas and release /session-history/window: messages must never drop to 0
        // (black flash) and must settle with all 24 full rows.
        drop(release_window);
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut tick = 0usize;
        while rt.state.messages.len() != 24
            || rt
                .state
                .reader
                .as_ref()
                .is_none_or(|reader| reader.provisional() || !reader.has_visible_window())
        {
            if tick < 4 {
                let _ = frames
                    .send(json!({
                        "type": "instance.event",
                        "instanceId": "owned",
                        "event": {
                            "type": "session.text.delta",
                            "data": {
                                "sessionID": "ses-warm",
                                "messageID": "warm-23",
                                "delta": "."
                            }
                        }
                    }))
                    .await;
            }
            tick += 1;
            pump(&mut rt);
            assert!(
                !rt.state.messages.is_empty(),
                "live SSE deltas during prefetch/reconciliation must never wipe transcript to empty"
            );
            assert!(
                Instant::now() < deadline,
                "ses-warm must settle with full 24-row authoritative window"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(rt.state.messages.first().unwrap().id, "warm-00");
        assert_eq!(rt.state.messages.last().unwrap().id, "warm-23");
    });
}
