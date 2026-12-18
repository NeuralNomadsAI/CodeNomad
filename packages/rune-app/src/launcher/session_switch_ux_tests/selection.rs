use super::super::bounded;
use super::{Gates, ux_fixture, ux_state};
use crate::State;
use rune::{Env, Runtime};
use std::time::{Duration, Instant};

#[test]
fn selection_cancelled_mission_does_not_discard_next_creation() {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (_hold, gate) = bounded(1);
        *gates.placement.lock().unwrap() = Some(gate);
        let (backend, _server, _frames) = ux_fixture(gates).await;
        backend.attest_server().await.unwrap();
        let (mut s, _) = ux_state(&backend);
        let mut tx = rune::Tx::default();
        super::super::choose_mission_conversation(
            &mut s,
            "ses-warm".into(),
            Some((1, 1)),
            None,
            &mut tx,
        );
        assert_eq!(
            super::super::pending_selection(&s).map(|(id, _)| id),
            Some("ses-warm")
        );
        super::super::choose(&mut s, "ses-a".into(), &mut tx);
        assert!(!super::super::selection_pending(&s));

        // The Mission panel is gone when the unrelated creation completes.
        super::super::search::deliver_created_fixture(&mut s, "ses-new", "New", false);
        assert_eq!(crate::workspace::active_session(&s), Some("ses-new"));
    });
}

#[test]
fn choose_child_ticket_and_mission_conversation_restore_warm_bookmark_on_frame_zero() {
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

        // Settle ses-warm and scroll up to mid-history.
        rt.update(|s, tx| super::super::choose(s, "ses-warm".into(), tx));
        let deadline = Instant::now() + Duration::from_secs(20);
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
        for _ in 0..8 {
            rt.wheel(700.0, 420.0, 180.0);
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(rt.scroll_at_bottom("history"), Some(false));

        // Switch away to ses-a so ses-warm is cached with its mid-history bookmark.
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

        // Gate placement and test both choose_child_ticket and choose_mission_conversation.
        let (_release_placement, placement_gate) = bounded(1);
        *gates.placement.lock().unwrap() = Some(placement_gate);

        rt.update(|s, tx| super::super::choose_child_ticket(s, "ses-warm".into(), None, tx));
        assert!(super::super::pending_warm_preview(&rt.state).is_some());
        rt.frame(1.0 / 60.0);
        assert!(rt.find("history-loading-skeleton").is_none());
        assert_eq!(
            rt.scroll_at_bottom("history"),
            Some(false),
            "choose_child_ticket must restore warm mid-history bookmark on Frame 0"
        );

        rt.update(|s, tx| {
            super::super::choose_mission_conversation(s, "ses-warm".into(), None, None, tx)
        });
        assert!(super::super::pending_warm_preview(&rt.state).is_some());
        rt.frame(1.0 / 60.0);
        assert!(rt.find("history-loading-skeleton").is_none());
        assert_eq!(
            rt.scroll_at_bottom("history"),
            Some(false),
            "choose_mission_conversation must restore warm mid-history bookmark on Frame 0"
        );
    });
}

#[test]
fn choose_after_opens_a_late_result_only_when_nothing_navigated_since() {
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
        let settle = |rt: &mut Runtime<State>, id: &str| {
            crate::workspace::active_session(&rt.state) == Some(id)
                && rt
                    .state
                    .reader
                    .as_ref()
                    .is_some_and(|reader| !reader.provisional() && reader.has_visible_window())
        };
        rt.update(|s, tx| super::super::choose(s, "ses-a".into(), tx));
        let deadline = Instant::now() + Duration::from_secs(20);
        while !settle(&mut rt, "ses-a") {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "could not settle ses-a");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // A navigation since the ticket was read wins: nothing is selected.
        let stale = rt.state.notifications.navigation_ticket();
        rt.update(|s, _| {
            s.notifications.supersede_navigation();
        });
        rt.update(|s, tx| super::super::choose_after(s, "ses-warm".into(), stale, tx));
        assert!(!rt.state.screen.launcher().unwrap().has_pending_selection());

        // A selection already under way also wins.
        let (release_placement, placement_gate) = bounded(1);
        *gates.placement.lock().unwrap() = Some(placement_gate);
        rt.update(|s, tx| super::super::choose(s, "ses-warm".into(), tx));
        let ticket = rt.state.notifications.navigation_ticket();
        rt.update(|s, tx| super::super::choose_after(s, "ses-other".into(), ticket, tx));
        assert_eq!(
            super::super::pending_selection(&rt.state).map(|(id, _)| id),
            Some("ses-warm")
        );
        drop(release_placement);
        let deadline = Instant::now() + Duration::from_secs(20);
        while !settle(&mut rt, "ses-warm") {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "could not settle ses-warm");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // Otherwise the result opens, holding the ticket it was dispatched with.
        let ticket = rt.state.notifications.navigation_ticket();
        rt.update(|s, tx| super::super::choose_after(s, "ses-a".into(), ticket, tx));
        let deadline = Instant::now() + Duration::from_secs(20);
        while !settle(&mut rt, "ses-a") {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "the late result did not open");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(rt.state.notifications.navigation_ticket(), ticket);
    });
}
