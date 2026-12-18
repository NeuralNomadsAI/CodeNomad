use super::*;
use rune::{Env, Runtime};

#[test]
fn visited_session_paints_provisional_rows_before_status_reads_and_reconciles() {
    crate::platform::block_on(async {
        let trace = Traces::default();
        let (backend, _server, _frames) = fixture(trace.clone(), None).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = fixture_state(&backend, true);
        crate::workspace::set_right_panel_tab(&mut state, crate::workspace::RightPanelTab::Status);
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1600.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();
        let pump = |rt: &mut Runtime<State>| {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            rt.frame(1.0 / 60.0);
        };
        for id in ["ses-b", "ses-a"] {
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
        assert!(rt.state.shell.visible(1));
        assert_eq!(
            crate::workspace::right_panel_tab(&rt.state),
            crate::workspace::RightPanelTab::Status
        );
        let (release, window_gate) = bounded(1);
        *trace.1.lock().unwrap() = Some(window_gate);
        let switched = Instant::now();
        rt.update(|s, tx| super::super::choose(s, "ses-b".into(), tx));
        let deadline = switched + Duration::from_secs(20);
        // Poll without drawing to distinguish data installation from the first drawn frame.
        while !rt
            .state
            .messages
            .iter()
            .any(|row| row.body == "First cold transcript")
        {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            assert!(
                Instant::now() < deadline,
                "could not restore the visited session"
            );
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        assert_eq!(crate::workspace::active_session(&rt.state), Some("ses-b"));
        let reader = rt.state.reader.as_ref().unwrap();
        assert!(reader.provisional());
        assert!(reader.blocks_send());
        assert!(crate::composer::confirmed_rows(Some(reader), &rt.state.messages).is_empty());
        assert!(crate::shell::panel_reads_deferred(&rt.state));
        assert_eq!(
            trace.count_after("destination-permission-mode", switched),
            0
        );
        assert_eq!(trace.count_after("destination-outline", switched), 0);
        assert_eq!(trace.count_after("panel-scripts", start), 1);
        rt.frame(1.0 / 60.0);
        assert!(
            rt.accessibility_json()
                .to_string()
                .contains("First cold transcript")
        );
        assert!(!crate::shell::panel_reads_deferred(&rt.state));
        assert_eq!(trace.count_after("window-response", switched), 0);
        eprintln!(
            "visited session provisional transcript: {:.2} ms",
            switched.elapsed().as_secs_f64() * 1000.0
        );
        release.close();
        while rt
            .state
            .reader
            .as_ref()
            .is_none_or(|reader| !reader.has_visible_window())
        {
            pump(&mut rt);
            assert!(
                Instant::now() < deadline,
                "could not reconcile the visited session"
            );
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        assert!(
            !crate::composer::confirmed_rows(rt.state.reader.as_ref(), &rt.state.messages)
                .is_empty()
        );
        assert_eq!(trace.count_after("window", switched), 1);
        while trace.count_after("permission-mode", switched) == 0
            || trace.count_after("destination-outline", switched) == 0
        {
            pump(&mut rt);
            assert!(
                Instant::now() < deadline,
                "panel and outline demand did not resume after drawing"
            );
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    });
}

#[test]
#[ignore = "headless native timing probe; use --ignored --nocapture"]
fn session_switch_frame_cost() {
    crate::platform::block_on(async {
        use crate::{git::Mode, workspace::RightPanelTab};
        for (name, panel, mode) in [
            ("closed", None, Mode::Workspace),
            ("status", Some(RightPanelTab::Status), Mode::Workspace),
            ("files", Some(RightPanelTab::Files), Mode::Workspace),
            ("git", Some(RightPanelTab::Files), Mode::Changes),
            ("commits", Some(RightPanelTab::Files), Mode::History),
            ("missions", Some(RightPanelTab::Missions), Mode::Workspace),
        ] {
            let trace = Traces::default();
            let (backend, _server, _frames) = fixture(trace.clone(), None).await;
            backend.attest_server().await.unwrap();
            let (mut state, initial) = fixture_state(&backend, true);
            crate::git::connected_placed(&mut state, &initial, "root");
            crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
            let mut rt = Runtime::new(state, crate::view, (1600.0, 900.0), Env::new(false, 1.0));
            let clock = Instant::now();
            for _ in 0..4 {
                rt.frame(1.0 / 60.0);
            }
            rt.update(|s, _| {
                if let Some(panel) = panel {
                    crate::workspace::set_right_panel_tab(s, panel);
                }
                crate::git::set_mode(s, mode);
            });
            let tick = |rt: &mut Runtime<State>| {
                let before = Instant::now();
                rt.update_if(|s, tx| crate::poll(s, clock.elapsed().as_secs_f64(), tx));
                rt.frame(1.0 / 60.0);
                before.elapsed()
            };
            tick(&mut rt);
            rt.update(|s, tx| {
                for (index, show) in [(0, true), (1, panel.is_some())] {
                    if s.shell.visible(index) != show {
                        crate::shell::toggle_panel(s, index, tx);
                    }
                }
            });
            let settle = Instant::now() + Duration::from_millis(650);
            while Instant::now() < settle {
                tick(&mut rt);
                tokio::time::sleep(Duration::from_millis(4)).await;
            }
            assert_eq!(
                crate::workspace::right_panel_tab(&rt.state),
                panel.unwrap_or_default()
            );
            assert_eq!(rt.state.shell.visible(1), panel.is_some());
            let (x, y) = rt.find("session-ses-b").expect("destination sidebar row");
            let start = Instant::now();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            let click_frame = tick(&mut rt);
            let mut worst = click_frame;
            let mut cpu = click_frame;
            let mut first_loading = None;
            let first = loop {
                let now = Instant::now();
                let tree = rt.accessibility_json().to_string();
                if tree.contains("First cold transcript") {
                    break now;
                }
                if tree.contains(crate::strings::t("history.navigation.loading")) {
                    first_loading.get_or_insert(now);
                }
                assert!(
                    start.elapsed() < Duration::from_secs(3),
                    "{name}: missing transcript"
                );
                tokio::time::sleep(Duration::from_millis(3)).await;
                let cost = tick(&mut rt);
                worst = worst.max(cost);
                cpu += cost;
            };
            let reads = trace.0.lock().unwrap();
            let dispatched = reads
                .iter()
                .filter(|(stage, at)| *stage == "panel-read" && *at >= start && *at < first)
                .count();
            let total = reads
                .iter()
                .filter(|(stage, at)| *stage == "http" && *at >= start && *at < first)
                .count();
            eprintln!(
                "{name}: click_frame={:.2}ms max_frame={:.2}ms main_total={:.2}ms transcript={:.2}ms loading={:.2}ms http={total} panel_http={dispatched}",
                click_frame.as_secs_f64() * 1000.0,
                worst.as_secs_f64() * 1000.0,
                cpu.as_secs_f64() * 1000.0,
                (first - start).as_secs_f64() * 1000.0,
                first_loading.map_or(f64::NAN, |at| (at - start).as_secs_f64() * 1000.0)
            );
        }
    });
}

#[test]
fn warm_rich_session_restores_hydrated_parts_before_window_response() {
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
        for id in ["ses-rich", "ses-a"] {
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
        let (release, window_gate) = bounded(1);
        *trace.1.lock().unwrap() = Some(window_gate);
        let switched = Instant::now();
        rt.update(|s, tx| super::super::choose(s, "ses-rich".into(), tx));
        let deadline = switched + Duration::from_secs(20);
        while crate::workspace::active_session(&rt.state) != Some("ses-rich")
            || rt.state.messages.len() < 2
        {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            assert!(Instant::now() < deadline, "could not restore ses-rich");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        assert!(rt.state.reader.as_ref().unwrap().provisional());
        let assistant = rt
            .state
            .messages
            .iter()
            .find(|row| row.id == "rich-asst")
            .expect("restored assistant row");
        assert!(
            !assistant.parts.is_empty(),
            "hydrated warm restore must preserve message parts before the window response arrives"
        );
        release.close();
    });
}

#[test]
fn warm_restore_rejects_stale_entry_after_background_prune() {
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
        for id in ["ses-rich", "ses-a"] {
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
        // Another client prunes ses-rich while ses-a is open; placement stamp stays unchanged,
        // but SSE hub advances ses-rich's history revision.
        let rich_fence = Backend {
            workspace: "owned".into(),
            session: "ses-rich".into(),
            ..backend.clone()
        }
        .history_fence();
        assert!(rich_fence.is_current());
        let _ = frames
            .send(json!({
                "type": "instance.event",
                "instanceId": "owned",
                "event": {
                    "type": "rpc.codenomad.session-pruning.pruned",
                    "data": { "sessionID": "ses-rich" }
                }
            }))
            .await;
        let deadline = Instant::now() + Duration::from_secs(3);
        while rich_fence.is_current() {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "SSE hub never observed prune");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }

        // Hold ses-rich's window response and return to ses-rich: warm cache must NOT paint stale parts.
        let (release, window_gate) = bounded(1);
        *trace.1.lock().unwrap() = Some(window_gate);
        rt.update(|s, tx| super::super::choose(s, "ses-rich".into(), tx));
        let deadline = Instant::now() + Duration::from_secs(20);
        while crate::workspace::active_session(&rt.state) != Some("ses-rich") {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "never bound back to ses-rich");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        for _ in 0..8 {
            pump(&mut rt);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(
            rt.state.messages.is_empty(),
            "pruned warm entry must be rejected instead of painting stale technical parts"
        );
        release.close();
    });
}
