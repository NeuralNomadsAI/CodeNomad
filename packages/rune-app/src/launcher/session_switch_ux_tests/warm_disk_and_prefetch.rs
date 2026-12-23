use super::super::bounded;
use super::{Gates, ux_fixture, ux_state};
use crate::State;
use rune::{Env, Runtime};
use serde_json::json;
use std::time::{Duration, Instant};

async fn settle_session(rt: &mut Runtime<State>, start: Instant, id: &str) {
    rt.update(|s, tx| super::super::choose(s, id.into(), tx));
    let deadline = Instant::now() + super::SETTLE_DEADLINE;
    while crate::workspace::active_session(&rt.state) != Some(id)
        || rt
            .state
            .reader
            .as_ref()
            .is_none_or(|reader| reader.provisional() || !reader.has_visible_window())
        || rt.find("history").is_none()
    {
        rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
        rt.frame(1.0 / 60.0);
        assert!(Instant::now() < deadline, "could not settle {id}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    rt.frame(1.0 / 60.0);
}

#[test]
fn disk_cached_session_paints_frame_zero_after_restart_and_preserves_reading_position_on_hydration()
{
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (backend, _server, _frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();

        // First window visits ses-rich (24 messages with tool + reasoning + prose) and writes disk cache.
        let disk_bytes = {
            let (mut state, initial) = ux_state(&backend);
            crate::git::connected_placed(&mut state, &initial, "root");
            crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
            let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
            let start = Instant::now();
            settle_session(&mut rt, start, "ses-rich").await;
            settle_session(&mut rt, start, "ses-a").await;
            rt.state.session_snapshots.encode_disk_bytes_for_test()
        };

        // Restarted window loads only the prose-only disk cache (no in-memory warm snapshots).
        let (mut state, initial) = ux_state(&backend);
        state
            .session_snapshots
            .load_disk_bytes_for_test(&disk_bytes);
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();
        let pump = |rt: &mut Runtime<State>| {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            rt.frame(1.0 / 60.0);
        };
        settle_session(&mut rt, start, "ses-a").await;

        // Hold placement, fast_tail and window so Frame 0 runs strictly from the disk copy.
        let (release_placement, placement_gate) = bounded(1);
        let (release_tail, tail_gate) = bounded(1);
        let (release_window, window_gate) = bounded(1);
        *gates.placement.lock().unwrap() = Some(placement_gate);
        *gates.fast_tail.lock().unwrap() = Some(tail_gate);
        *gates.window.lock().unwrap() = Some(window_gate);

        rt.update(|s, tx| super::super::choose(s, "ses-rich".into(), tx));
        assert!(
            super::super::pending_warm_preview(&rt.state).is_some_and(|(snap, _)| !snap.hydrated),
            "disk-cached session must paint on Frame 0 as an unhydrated preview"
        );
        rt.frame(1.0 / 60.0);
        assert!(
            rt.find("history-loading-skeleton").is_none(),
            "disk-cached session must not show a loading skeleton on Frame 0"
        );
        assert!(
            rt.find("pending-composer-shell").is_some(),
            "sending must stay unavailable while placement is in flight"
        );
        let frame0_a11y = rt.accessibility_json().to_string();
        assert!(
            frame0_a11y.contains("rich assistant reply") || frame0_a11y.contains("rich user turn"),
            "disk-cached prose must be visible immediately on Frame 0"
        );

        // Release placement while keeping fast_tail and window gated so the user can scroll up on
        // the prose-only disk preview before full hydrated rows (with tool cards) arrive.
        drop(release_placement);
        let deadline = Instant::now() + super::SETTLE_DEADLINE;
        while crate::workspace::active_session(&rt.state) != Some("ses-rich") {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "placement did not bind ses-rich");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        assert!(
            rt.state.reader.as_ref().unwrap().blocks_send(),
            "sending must stay blocked until the fresh authoritative read settles"
        );

        // Scroll up mid-history while viewing the prose-only disk preview.
        for _ in 0..2 {
            rt.wheel(700.0, 420.0, 140.0);
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(rt.scroll_at_bottom("history"), Some(false));
        let bounds = rt.state.tool_diff_preferences.history_bounds.get();
        let before_hydrate = rt
            .state
            .transcript_display
            .reading()
            .live_bookmark(bounds, false);
        let crate::chat::reading::Bookmark::Message {
            id: anchor_id,
            offset: anchor_offset,
        } = before_hydrate
        else {
            panic!("expected mid-history anchor on disk preview, got {before_hydrate:?}");
        };

        // The short tail arrives first: it must not replace a disk copy the reader scrolled up in.
        drop(release_tail);
        for _ in 0..30 {
            pump(&mut rt);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(rt.scroll_at_bottom("history"), Some(false));

        // Release window so full hydrated rows with tool/reasoning cards replace the disk prose.
        drop(release_window);
        let deadline = Instant::now() + super::SETTLE_DEADLINE;
        while rt.state.messages.len() != 24
            || rt
                .state
                .reader
                .as_ref()
                .is_none_or(|reader| reader.provisional() || !reader.has_visible_window())
        {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "ses-rich did not settle");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
        assert!(
            !rt.state.reader.as_ref().unwrap().blocks_send(),
            "sending becomes available once the fresh read settles"
        );
        assert_eq!(rt.scroll_at_bottom("history"), Some(false));
        let after_hydrate = rt
            .state
            .transcript_display
            .reading()
            .live_bookmark(bounds, false);
        match after_hydrate {
            crate::chat::reading::Bookmark::Message { id, offset } => {
                assert_eq!(
                    id, anchor_id,
                    "hydrating disk preview with taller tool/reasoning rows must keep anchored message"
                );
                assert!(
                    (offset - anchor_offset).abs() < 4.0,
                    "hydrating disk preview must not jump reading offset ({anchor_offset} vs {offset})"
                );
            }
            other => panic!("expected preserved mid-history anchor after hydration, got {other:?}"),
        }
    });
}

#[test]
fn disk_cached_deleted_moved_or_reverted_session_is_cleared_after_fresh_read() {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (backend, _server, _frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();

        // Populate disk cache for ses-warm, ses-cold, and ses-rich, then simulate restart.
        let disk_bytes = {
            let (mut state, initial) = ux_state(&backend);
            crate::git::connected_placed(&mut state, &initial, "root");
            crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
            let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
            let start = Instant::now();
            for id in ["ses-warm", "ses-cold", "ses-rich", "ses-a"] {
                settle_session(&mut rt, start, id).await;
            }
            rt.state.session_snapshots.encode_disk_bytes_for_test()
        };

        let (mut state, initial) = ux_state(&backend);
        state
            .session_snapshots
            .load_disk_bytes_for_test(&disk_bytes);
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();
        let pump = |rt: &mut Runtime<State>| {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            rt.frame(1.0 / 60.0);
        };
        settle_session(&mut rt, start, "ses-a").await;

        // 1. Deleted session (404): disk preview shows on Frame 0, then clears on placement 404.
        gates.deleted.lock().unwrap().insert("ses-warm".into());
        let (release_placement, placement_gate) = bounded(1);
        *gates.placement.lock().unwrap() = Some(placement_gate);
        rt.update(|s, tx| super::super::choose(s, "ses-warm".into(), tx));
        assert!(super::super::pending_warm_preview(&rt.state).is_some());
        drop(release_placement);
        let deadline = Instant::now() + super::SETTLE_DEADLINE;
        while super::super::pending_selection(&rt.state).is_some() {
            pump(&mut rt);
            assert!(
                Instant::now() < deadline,
                "deleted placement did not finish"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(super::super::pending_warm_preview(&rt.state).is_none());
        assert_eq!(crate::workspace::active_session(&rt.state), Some("ses-a"));
        assert!(
            rt.state
                .session_snapshots
                .peek_warm_session(&backend, "ux-switch-fixture", "/private", "ses-warm")
                .is_none(),
            "deleted session must be purged from session_snapshots"
        );

        // 2. Moved session (403): disk preview clears and is purged from cache on placement 403.
        gates.moved.lock().unwrap().insert("ses-cold".into());
        let (release_placement, placement_gate) = bounded(1);
        *gates.placement.lock().unwrap() = Some(placement_gate);
        rt.update(|s, tx| super::super::choose(s, "ses-cold".into(), tx));
        assert!(super::super::pending_warm_preview(&rt.state).is_some());
        drop(release_placement);
        let deadline = Instant::now() + super::SETTLE_DEADLINE;
        while super::super::pending_selection(&rt.state).is_some() {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "moved placement did not finish");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(super::super::pending_warm_preview(&rt.state).is_none());
        assert_eq!(crate::workspace::active_session(&rt.state), Some("ses-a"));
        assert!(
            rt.state
                .session_snapshots
                .peek_warm_session(&backend, "ux-switch-fixture", "/private", "ses-cold")
                .is_none(),
            "moved session must be purged from session_snapshots"
        );

        // 3. Reverted session: disk had 24 rows, server now has revert at rich-06 (only 6 rows).
        gates
            .reverted
            .lock()
            .unwrap()
            .insert("ses-rich".into(), "rich-06".into());
        *gates.placement.lock().unwrap() = None;
        rt.update(|s, tx| super::super::choose(s, "ses-rich".into(), tx));
        let deadline = Instant::now() + super::SETTLE_DEADLINE;
        while crate::workspace::active_session(&rt.state) != Some("ses-rich")
            || rt
                .state
                .reader
                .as_ref()
                .is_none_or(|reader| reader.provisional() || !reader.has_visible_window())
        {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "reverted session did not settle");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(rt.state.messages.len(), 6);
        assert!(
            rt.state
                .messages
                .iter()
                .all(|row| row.id.as_str() < "rich-06"),
            "reverted messages from stale disk copy must never remain current after fresh read"
        );
    });
}

#[test]
fn uncached_session_paints_arrived_messages_before_placement_respects_filters_and_corrects_on_disagreement()
 {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (backend, _server, _frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = ux_state(&backend);
        // Hide tools and reasoning so we also verify filters on early arrived messages.
        crate::settings::fixture_transcript(
            &mut state,
            json!({
                "showThinking": false,
                "toolVisibility": { "bash": "hidden" }
            }),
        );
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();
        let pump = |rt: &mut Runtime<State>| {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            rt.frame(1.0 / 60.0);
        };
        settle_session(&mut rt, start, "ses-a").await;
        // The fixture's /api/config may have refreshed the display settings while settling.
        crate::settings::fixture_transcript(
            &mut rt.state,
            json!({
                "showThinking": false,
                "toolVisibility": { "bash": "hidden" }
            }),
        );

        // 1. Uncached ses-rich: gate placement and window while fast_tail responds immediately.
        let (release_placement, placement_gate) = bounded(1);
        let (release_window, window_gate) = bounded(1);
        *gates.placement.lock().unwrap() = Some(placement_gate);
        *gates.window.lock().unwrap() = Some(window_gate);

        rt.update(|s, tx| super::super::choose(s, "ses-rich".into(), tx));
        assert!(super::super::pending_warm_preview(&rt.state).is_none());
        rt.frame(1.0 / 60.0);
        assert!(rt.find("history-loading-skeleton").is_some());

        // Pump while placement is STILL blocked: arrived fast_tail messages must paint at once!
        let deadline = Instant::now() + super::SETTLE_DEADLINE;
        while super::super::pending_warm_preview(&rt.state).is_none() {
            pump(&mut rt);
            assert!(
                Instant::now() < deadline,
                "arrived fast_tail messages must paint before placement returns"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        rt.frame(1.0 / 60.0);
        assert_eq!(
            super::super::pending_selection(&rt.state).map(|(id, _)| id),
            Some("ses-rich"),
            "placement is still in flight"
        );
        assert!(
            rt.find("history-loading-skeleton").is_none(),
            "skeleton must disappear as soon as uncached messages arrive"
        );
        assert!(
            rt.find("pending-composer-shell").is_some(),
            "sending stays unavailable before placement settles"
        );
        let early_a11y = rt.accessibility_json().to_string();
        assert!(
            early_a11y.contains("rich assistant reply 23"),
            "arrived prose must paint before placement returns"
        );
        assert!(
            !early_a11y.contains("Hidden reasoning block")
                && !early_a11y.contains("tool-output-secret"),
            "active transcript filter must hide filtered tools and reasoning in early preview"
        );

        // Placement disagrees: ses-rich was actually reverted at rich-14 (which is inside the tail).
        gates
            .reverted
            .lock()
            .unwrap()
            .insert("ses-rich".into(), "rich-14".into());
        drop(release_placement);
        let deadline = Instant::now() + super::SETTLE_DEADLINE;
        while crate::workspace::active_session(&rt.state) != Some("ses-rich") {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "placement did not bind ses-rich");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            rt.state
                .messages
                .iter()
                .all(|row| row.id.as_str() < "rich-14"),
            "placement revert boundary must immediately drop reverted rows from early fast_tail"
        );
        drop(release_window);
        let deadline = Instant::now() + super::SETTLE_DEADLINE;
        while rt.state.messages.len() != 14
            || rt
                .state
                .reader
                .as_ref()
                .is_none_or(|reader| reader.provisional() || !reader.has_visible_window())
        {
            pump(&mut rt);
            assert!(
                Instant::now() < deadline,
                "reverted ses-rich did not settle"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(rt.state.messages.last().unwrap().id, "rich-13");

        // 2. Uncached ses-cold: arrives early, then placement disagrees with 404 deleted -> clears!
        gates.deleted.lock().unwrap().insert("ses-cold".into());
        let (release_placement, placement_gate) = bounded(1);
        let (_hold_window, window_gate) = bounded(1);
        *gates.placement.lock().unwrap() = Some(placement_gate);
        *gates.window.lock().unwrap() = Some(window_gate);
        rt.update(|s, tx| super::super::choose(s, "ses-cold".into(), tx));
        let deadline = Instant::now() + super::SETTLE_DEADLINE;
        while super::super::pending_warm_preview(&rt.state).is_none() {
            pump(&mut rt);
            assert!(
                Instant::now() < deadline,
                "ses-cold fast_tail did not arrive"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        drop(release_placement);
        let deadline = Instant::now() + super::SETTLE_DEADLINE;
        while super::super::pending_selection(&rt.state).is_some() {
            pump(&mut rt);
            assert!(
                Instant::now() < deadline,
                "deleted placement did not resolve"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(super::super::pending_warm_preview(&rt.state).is_none());
        assert_eq!(
            crate::workspace::active_session(&rt.state),
            Some("ses-rich"),
            "404 placement disagreement must clear early preview and keep previous session current"
        );
    });
}
