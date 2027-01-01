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
fn a_place_inside_a_decision_stays_in_the_reply_before_placement() {
    use super::reading_position::{choose, open};
    use crate::chat::reading::Bookmark;

    crate::platform::block_on(async {
        let gates = Gates::default();
        let (backend, _server, _frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let mut rt = open(&backend, None);
        let start = Instant::now();
        choose(&mut rt, start, "ses-warm").await;
        // The saved place includes a list of decisions absent from the cached reply.
        let place = Bookmark::Message {
            id: "warm-09".into(),
            offset: -1700.0,
        };
        rt.state
            .reader
            .as_mut()
            .unwrap()
            .anchor_in_place(place.clone());
        choose(&mut rt, start, "ses-a").await;

        let (_release, gate) = bounded(1);
        *gates.placement.lock().unwrap() = Some(gate);
        rt.update(|s, tx| super::super::choose(s, "ses-warm".into(), tx));
        let (warm, _) = super::super::pending_warm_preview(&rt.state).unwrap();
        assert_eq!(warm.bookmark, place);
        rt.frame(1.0 / 60.0);
        let top = rt.presented("history").unwrap().0[1];
        let [_, y, _, h] = rt.presented("warm-09").expect("reply missing").0;
        assert!(
            y <= top && y + h > top,
            "left the saved reply: {y} + {h} vs {top}"
        );
    });
}

#[test]
fn warm_session_switch_paints_frame_zero_synchronously_preserves_scroll_and_reconciles_silently() {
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

        // Visit ses-warm first and settle its 24 hydrated messages.
        rt.update(|s, tx| super::super::choose(s, "ses-warm".into(), tx));
        let deadline = Instant::now() + super::SETTLE_DEADLINE;
        while crate::workspace::active_session(&rt.state) != Some("ses-warm")
            || rt.state.messages.len() != 24
            || rt
                .state
                .reader
                .as_ref()
                .is_none_or(|reader| reader.provisional() || !reader.has_visible_window())
            || rt.find("history").is_none()
        {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "could not settle ses-warm");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }

        // Scroll up inside ses-warm so a mid-history message is anchored (not bottom).
        for _ in 0..8 {
            rt.wheel(700.0, 420.0, 180.0);
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(
            rt.scroll_at_bottom("history"),
            Some(false),
            "ses-warm must be scrolled away from bottom before switching away"
        );
        let bounds = rt.state.tool_diff_preferences.history_bounds.get();
        let saved_bookmark = rt
            .state
            .reader
            .as_ref()
            .unwrap()
            .bookmark_at(rt.state.transcript_display.reading(), bounds);
        assert!(
            matches!(
                saved_bookmark,
                crate::chat::reading::Bookmark::Message { .. }
            ),
            "expected a mid-history message bookmark, got {saved_bookmark:?}"
        );

        // Switch away to ses-a so ses-warm is cached in memory with its bookmark.
        rt.update(|s, tx| super::super::choose(s, "ses-a".into(), tx));
        let deadline = Instant::now() + super::SETTLE_DEADLINE;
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

        // Hold BOTH placement and history window behind gates so Frame 0 runs before any HTTP reply.
        let (release_placement, placement_gate) = bounded(1);
        let (release_window, window_gate) = bounded(1);
        *gates.placement.lock().unwrap() = Some(placement_gate);
        *gates.window.lock().unwrap() = Some(window_gate);

        let switched = Instant::now();
        rt.update(|s, tx| super::super::choose(s, "ses-warm".into(), tx));
        assert_eq!(
            super::super::pending_selection(&rt.state).map(|(id, _)| id),
            Some("ses-warm"),
            "placement is gated so pending_selection must be active on Frame 0"
        );
        assert!(
            super::super::pending_warm_preview(&rt.state).is_some(),
            "warm snapshot must be available synchronously on Frame 0"
        );

        // Frame 0: paint immediately while placement is still blocked!
        rt.frame(1.0 / 60.0);
        assert!(
            rt.find("history-loading-skeleton").is_none(),
            "warm session switch must never flash a loading skeleton or blank screen"
        );
        assert!(
            rt.find("pending-composer-shell").is_some(),
            "composer chrome must remain painted during warm Frame 0"
        );
        let frame0 = super::texts(&rt);
        assert!(
            frame0.contains("warm user turn") || frame0.contains("warm assistant reply"),
            "warm session hydrated messages must paint synchronously on Frame 0"
        );
        assert_eq!(
            gates.count_after("fast-tail", switched),
            0,
            "warm session switch must not issue a redundant fast-tail request"
        );

        // Release placement while keeping /session-history/window gated.
        drop(release_placement);
        let deadline = Instant::now() + super::SETTLE_DEADLINE;
        while crate::workspace::active_session(&rt.state) != Some("ses-warm") {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "placement did not bind ses-warm");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(rt.state.messages.len(), 24);
        assert!(
            rt.state.transcript_display.messages.backend().is_some(),
            "backend metadata handle must be seeded immediately on bind_at"
        );
        assert_eq!(
            rt.state.reader.as_ref().unwrap().bookmark(),
            &saved_bookmark,
            "warm restore must preserve the saved mid-history bookmark on bind_at"
        );
        let warm_ptrs: Vec<usize> = rt
            .state
            .messages
            .iter()
            .map(|row| Arc::as_ptr(row) as usize)
            .collect();

        // Release authoritative window and verify silent reconciliation with Arc reuse.
        drop(release_window);
        let deadline = Instant::now() + super::SETTLE_DEADLINE;
        while rt
            .state
            .reader
            .as_ref()
            .is_none_or(|reader| reader.provisional() || !reader.has_visible_window())
        {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "ses-warm did not reconcile");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let settled_ptrs: Vec<usize> = rt
            .state
            .messages
            .iter()
            .map(|row| Arc::as_ptr(row) as usize)
            .collect();
        assert_eq!(
            settled_ptrs, warm_ptrs,
            "unchanged warm reconciliation must reuse existing Arc<Message> rows without reflow"
        );
        assert_eq!(
            rt.scroll_at_bottom("history"),
            Some(false),
            "warm reconciliation must keep the restored mid-history scroll position"
        );
    });
}

#[test]
fn warm_preview_frame_zero_isolates_usage_reading_and_inert_controls() {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (backend, _server, _frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = ux_state(&backend);
        crate::settings::fixture_transcript(
            &mut state,
            json!({"showUsageMetrics": true, "usageMetricsExpansion": "expanded"}),
        );
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();
        let pump = |rt: &mut Runtime<State>| {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            rt.frame(1.0 / 60.0);
        };

        // Visit ses-usage-b (warm target) then ses-usage-a (departing session with distinct usage).
        for id in ["ses-usage-b", "ses-usage-a"] {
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
                pump(&mut rt);
                assert!(Instant::now() < deadline, "could not settle {id}");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            rt.frame(1.0 / 60.0);
        }
        let departing_passage = rt
            .state
            .transcript_display
            .reading()
            .passage_message()
            .map(str::to_owned);

        // Re-apply expanded usage preference in case fixture /api/config refreshed defaults.
        crate::settings::fixture_transcript(
            &mut rt.state,
            json!({"showUsageMetrics": true, "usageMetricsExpansion": "expanded"}),
        );
        assert_eq!(
            crate::settings::message_usage_visibility(&rt.state),
            "expanded"
        );
        // Gate placement and switch to warm ses-usage-b; inspect Frame 0.
        let (_release_placement, placement_gate) = bounded(1);
        *gates.placement.lock().unwrap() = Some(placement_gate);
        rt.update(|s, tx| super::super::choose(s, "ses-usage-b".into(), tx));
        assert!(super::super::pending_warm_preview(&rt.state).is_some());
        rt.frame(1.0 / 60.0);

        // 1. Incoming usage key renders for ub-01, NEVER departing ua-01's key or numbers,
        //    and `.inert()` prevents hit-testing interactive controls during preview.
        let elements = rt.elements();
        let keys: Vec<Option<&str>> = elements.iter().map(|el| el.key.as_deref()).collect();
        assert!(
            keys.contains(&Some("toggle-message-usage-ub-01")),
            "Frame-0 warm preview must render incoming session usage (ub-01)"
        );
        assert!(
            !keys.contains(&Some("toggle-message-usage-ua-01")),
            "Frame-0 warm preview must never leak departing session usage key (ua-01)"
        );
        let toggle_el = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("toggle-message-usage-ub-01"))
            .expect("usage toggle element exists in layout tree");
        let [x, y, w, h] = toggle_el.rect;
        let before_expanded = rt
            .state
            .transcript_display
            .expanded("message-usage-ub-01", true);
        rt.pointer_down(x + w * 0.5, y + h * 0.5);
        rt.pointer_up(x + w * 0.5, y + h * 0.5);
        rt.frame(1.0 / 60.0);
        assert_eq!(
            rt.state
                .transcript_display
                .expanded("message-usage-ub-01", true),
            before_expanded,
            "Frame-0 warm preview history must be inert so clicks never mutate departing Display state"
        );
        let shown = super::texts(&rt);
        assert!(
            !shown.contains("42.50") && !shown.contains("99,999") && !shown.contains("99999"),
            "Frame-0 warm preview must not leak departing session token/cost figures"
        );
        // 2. Preview renders static file chip (no live download button targeting departing backend).
        assert!(
            !keys.contains(&Some("download-file-ub-00")),
            "Frame-0 warm preview must render static file chip without live download button"
        );
        // 3. Departing session's Reading.passage is untouched (never overwritten with ub-* IDs).
        let after_passage = rt
            .state
            .transcript_display
            .reading()
            .passage_message()
            .map(str::to_owned);
        assert_eq!(
            after_passage, departing_passage,
            "Frame-0 warm preview must never mutate departing session Reading.passage"
        );
    });
}

#[test]
fn warm_preview_cleared_on_auth_revocation_forget_and_delete() {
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

        for id in ["ses-warm", "ses-a"] {
            rt.update(|s, tx| super::super::choose(s, id.into(), tx));
            let deadline = Instant::now() + super::SETTLE_DEADLINE;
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

        // Gate placement and trigger pending warm preview.
        let (_release_placement, placement_gate) = bounded(1);
        *gates.placement.lock().unwrap() = Some(placement_gate);
        rt.update(|s, tx| super::super::choose(s, "ses-warm".into(), tx));
        assert!(super::super::pending_warm_preview(&rt.state).is_some());

        // 1. Deleting / retiring the pending session clears ColdSelection.warm immediately.
        super::super::clear_pending_warm_preview(&mut rt.state, Some("ses-other"));
        assert!(super::super::pending_warm_preview(&rt.state).is_some());
        super::super::clear_pending_warm_preview(&mut rt.state, Some("ses-warm"));
        assert!(super::super::pending_warm_preview(&rt.state).is_none());

        // 2. Re-trigger warm preview, then forget_saved clears both cache and pending warm preview.
        rt.update(|s, tx| super::super::choose(s, "ses-warm".into(), tx));
        assert!(super::super::pending_warm_preview(&rt.state).is_some());
        crate::chat::session_cache::forget_saved(&mut rt.state, false);
        assert!(super::super::pending_warm_preview(&rt.state).is_none());
        assert_eq!(rt.state.session_snapshots.retained_bytes(), 0);

        // 3. Re-warm ses-warm, trigger pending preview, then revoke auth via settings::authentication_required.
        *gates.placement.lock().unwrap() = None;
        for id in ["ses-warm", "ses-a"] {
            rt.update(|s, tx| super::super::choose(s, id.into(), tx));
            let deadline = Instant::now() + super::SETTLE_DEADLINE;
            while crate::workspace::active_session(&rt.state) != Some(id)
                || rt
                    .state
                    .reader
                    .as_ref()
                    .is_none_or(|reader| reader.provisional() || !reader.has_visible_window())
            {
                pump(&mut rt);
                assert!(Instant::now() < deadline, "could not re-settle {id}");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
        let (_hold_placement, gate2) = bounded(1);
        *gates.placement.lock().unwrap() = Some(gate2);
        rt.update(|s, tx| super::super::choose(s, "ses-warm".into(), tx));
        assert!(super::super::pending_warm_preview(&rt.state).is_some());
        let expired = rt
            .state
            .screen
            .launcher()
            .and_then(|l| l.connection.clone())
            .unwrap();
        assert!(crate::settings::authentication_required(
            &mut rt.state,
            &expired
        ));
        assert_eq!(rt.state.session_snapshots.retained_bytes(), 0);
        assert!(super::super::pending_warm_preview(&rt.state).is_none());
    });
}

#[test]
fn warm_preview_frame_zero_blocks_passive_observers_local_images_and_departing_permissions() {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (backend, _server, _frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = ux_state(&backend);
        crate::settings::fixture_transcript(
            &mut state,
            json!({"toolGroupVisibility": "collapsed"}),
        );
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();
        let pump = |rt: &mut Runtime<State>| {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            rt.frame(1.0 / 60.0);
        };

        // Warm ses-obs-b (task card, image attachment, read group, local-image prose),
        // then settle on departing ses-obs-a (tool output carrying shot.png).
        for id in ["ses-obs-b", "ses-obs-a"] {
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
                pump(&mut rt);
                assert!(Instant::now() < deadline, "could not settle {id}");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            rt.frame(1.0 / 60.0);
        }

        // Re-apply collapsed tool group visibility and inject a departing pending permission
        // on ses-obs-a that collides with ses-obs-b's (ob-01, r1) tool call.
        crate::settings::fixture_transcript(
            &mut rt.state,
            json!({"toolGroupVisibility": "collapsed"}),
        );
        rt.state.transcript_display.clear_passive_observers();
        let departing_agent = rt.state.agent.as_mut().expect("departing agent live");
        departing_agent.permissions = crate::agent_api::permissions(
            &json!({"data": [{
                "id": "perm-depart",
                "sessionID": "ses-obs-a",
                "action": "read",
                "resources": [],
                "source": { "type": "tool", "id": "r1", "messageID": "ob-01" }
            }]}),
            "ses-obs-a",
        )
        .unwrap();

        let (children_before, pictures_before, clock_visible_before, clock_shown_before) =
            rt.state.transcript_display.passive_observer_counts();
        let before_switch = Instant::now();

        // Gate placement and switch to warm ses-obs-b; render and poll Frame 0.
        let (_release_placement, placement_gate) = bounded(1);
        *gates.placement.lock().unwrap() = Some(placement_gate);
        rt.update(|s, tx| super::super::choose(s, "ses-obs-b".into(), tx));
        assert!(super::super::pending_warm_preview(&rt.state).is_some());
        rt.frame(1.0 / 60.0);
        pump(&mut rt);
        tokio::time::sleep(Duration::from_millis(20)).await;
        pump(&mut rt);

        // 1. Frame-0 passive observers must not mutate departing Children, Pictures, or tool_clock,
        //    nor issue departing-backend child fetches.
        let (children_after, pictures_after, clock_visible_after, clock_shown_after) =
            rt.state.transcript_display.passive_observer_counts();
        assert_eq!(
            children_after, children_before,
            "Frame-0 warm preview task card must not mutate departing Children"
        );
        assert_eq!(
            gates.count_after("child-read", before_switch),
            0,
            "Frame-0 warm preview task card must not fetch child sessions on departing backend"
        );
        assert_eq!(
            pictures_after, pictures_before,
            "Frame-0 warm preview media/local-images must not mutate departing Pictures"
        );
        assert_eq!(
            clock_visible_after, clock_visible_before,
            "Frame-0 warm preview running tool must not register in departing tool_clock.visible"
        );
        assert_eq!(
            clock_shown_after, clock_shown_before,
            "Frame-0 warm preview running tool must not write to departing tool_clock.shown"
        );

        // 2. local_images::prepare must not resolve shot.png from departing ses-obs-a's messages,
        //    and Groups::project_preview must ignore departing ses-obs-a's pending permission so
        //    r0 + r1 stay collapsed as one group.
        let elements = rt.elements();
        let keys: Vec<Option<&str>> = elements.iter().map(|el| el.key.as_deref()).collect();
        assert!(
            !keys
                .iter()
                .any(|k| k.is_some_and(|k| k.contains("-local-image-"))),
            "Frame-0 warm preview must not lift local images from departing s.messages; keys={keys:?}"
        );
        assert!(
            keys.iter()
                .any(|k| k.is_some_and(|k| k.starts_with("group-") && k.contains("r0"))),
            "Frame-0 warm preview must keep r0+r1 grouped and ignore departing session permissions; keys={keys:?}"
        );
    });
}
