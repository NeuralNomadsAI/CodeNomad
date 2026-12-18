use super::*;
use rune::{Env, Runtime};

#[test]
fn cold_switch_can_paint_while_the_stream_is_still_opening() {
    crate::platform::block_on(async {
        let trace = Traces::default();
        let (_hold, gate) = bounded(1);
        let (backend, _server, _frames) = fixture(trace.clone(), Some(gate)).await;
        backend.attest_server().await.unwrap();
        let (state, _) = fixture_state(&backend, false);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
        let start = Instant::now();
        rt.update(|s, tx| super::super::choose(s, "ses-b".into(), tx));
        while !rt
            .state
            .messages
            .iter()
            .any(|row| row.body.contains("First cold transcript"))
        {
            rt.update(|s, tx| {
                super::super::poll(s, tx);
                crate::chat::events::poll_chat(s, 64);
            });
            assert!(
                start.elapsed() < Duration::from_secs(3),
                "placement-checked HTTP window never painted"
            );
            tokio::time::sleep(Duration::from_millis(4)).await;
        }
        assert!(trace.time("sse-open").is_none());
        assert_eq!(trace.count_after("window", start), 1);
        assert!(rt.state.reader.as_ref().unwrap().provisional());
    });
}

#[test]
fn cold_switch_shares_one_window_and_keeps_the_checkout_catalogue() {
    crate::platform::block_on(async {
        let trace = Traces::default();
        let (backend, _server, frames) = fixture(trace.clone(), None).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = fixture_state(&backend, true);
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);

        let view = |s: &State, cx: &mut rune::Cx<State>| crate::view(s, cx);
        let mut rt = Runtime::new(state, view, (1400.0, 900.0), Env::new(false, 1.0));
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
        let settle = Instant::now() + Duration::from_secs(3);
        while rt.state.agent.as_ref().is_none_or(|a| !a.idle())
            || rt.state.phase != Phase::Ready
            || trace.time("model").is_none()
            || !rt.state.composer.picker.commands_settled()
        {
            assert!(
                Instant::now() < settle,
                "initial workspace catalogue did not settle"
            );
            crate::chat::events::poll_chat(&mut rt.state, 64);
            rt.update_if(|s, tx| s.composer.picker.poll(&s.reads, &s.wake, tx));
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        let start = Instant::now();
        let baseline = std::env::var_os("RUNE_BENCH_BASELINE").is_some();
        rt.update(|s, tx| super::super::choose(s, "ses-b".into(), tx));
        if !baseline {
            rt.update(|s, tx| {
                // A still owns committed user history while B is in the loading state.
                s.messages.push(
                    crate::history::decode_message(&json!({
                        "id":"old-row", "type":"user", "text":"Previous conversation"
                    }))
                    .unwrap()
                    .into(),
                );
                crate::shell::command_palette::run_undo(s, tx);
                crate::shell::shortcuts::confirm_escape_abort(s, tx);
                crate::shell::shortcuts::confirm_escape_abort(s, tx);
                crate::chat::background_session(s);
            });
        }
        let first = loop {
            rt.update(|s, tx| {
                super::super::poll(s, tx);
                crate::chat::events::poll_chat(s, 64);
                crate::timeline::poll(s, tx);
            });
            if rt.state.messages.iter().any(|row| row.id == "cold-row") {
                rt.frame(1.0 / 60.0);
                if rt
                    .accessibility_json()
                    .to_string()
                    .contains("First cold transcript")
                {
                    break Instant::now();
                }
            }
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "first transcript never arrived; trace={:?}",
                trace.0.lock().unwrap()
            );
            tokio::time::sleep(Duration::from_millis(2)).await;
        };
        assert_eq!(crate::workspace::active_session(&rt.state), Some("ses-b"));
        if !baseline {
            assert!(trace.time("window").unwrap() < trace.time("placement-done").unwrap());
            let elapsed = first - start;
            assert!(
                elapsed < Duration::from_millis(400),
                "cold switch first transcript took {} ms",
                elapsed.as_millis()
            );
            rt.update(crate::shell::command_palette::run_undo);
        }
        let min_until = Instant::now() + Duration::from_millis(450);
        let outline_deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < min_until
            || (!baseline
                && !rt.state.transcript_display.timeline.has_outline()
                && Instant::now() < outline_deadline)
        {
            rt.update(|s, tx| {
                crate::chat::events::poll_chat(s, 64);
                crate::timeline::poll(s, tx);
            });
            tokio::time::sleep(Duration::from_millis(4)).await;
        }
        let models = trace.count_after("model", start);
        let other = trace.count_after("catalogue", start);
        eprintln!(
            "cold switch first transcript={} ms; workspace catalogue GETs={}",
            (first - start).as_millis(),
            models + other
        );
        if !baseline {
            assert_eq!(
                models + other,
                0,
                "switch repeated workspace catalogue reads"
            );
            assert_eq!(trace.count_after("mutation", start), 0);
            assert_eq!(
                trace.count_after("window", start),
                1,
                "cold prefetch and active reader must share the same latest page"
            );
            assert!(
                !rt.state.reader.as_ref().unwrap().provisional(),
                "the shared read must become the authoritative reader page"
            );
            assert!(rt.state.transcript_display.timeline.has_outline());
            assert!(trace.time("outline").unwrap() >= trace.time("window-response").unwrap());
            let deadline = Instant::now() + Duration::from_secs(2);
            while rt
                .state
                .reader
                .as_ref()
                .is_none_or(|reader| !reader.has_visible_window())
            {
                assert!(
                    Instant::now() < deadline,
                    "authoritative transcript did not settle"
                );
                rt.update(|s, _| {
                    crate::chat::events::poll_chat(s, 64);
                });
                tokio::time::sleep(Duration::from_millis(4)).await;
            }
            rt.update(crate::shell::command_palette::run_undo);
            while trace.count_after("mutation", start) == 0 {
                assert!(
                    Instant::now() < deadline,
                    "authoritative Undo did not dispatch"
                );
                tokio::time::sleep(Duration::from_millis(4)).await;
            }
            rt.update(|s, tx| super::super::choose(s, "ses-slow".into(), tx));
            let deadline = Instant::now() + Duration::from_secs(2);
            while crate::workspace::active_session(&rt.state) != Some("ses-slow")
                || !rt.state.conversation_stream_connected
                || trace.time("slow-window").is_none()
            {
                rt.update(|s, tx| {
                    super::super::poll(s, tx);
                    crate::chat::events::poll_chat(s, 64);
                    crate::timeline::poll(s, tx);
                });
                assert!(
                    Instant::now() < deadline,
                    "slow session reads never started"
                );
                tokio::time::sleep(Duration::from_millis(4)).await;
            }
            assert_eq!(trace.count_after("slow-window", start), 1);
            rt.update(|s, tx| {
                super::super::choose(s, "ses-next".into(), tx);
            });
            let deadline = Instant::now() + Duration::from_secs(2);
            while crate::workspace::active_session(&rt.state) != Some("ses-next")
                || trace.time("cancelled-window").is_none()
                || trace.time("slow-outline").is_none()
            {
                rt.update(|s, tx| {
                    super::super::poll(s, tx);
                    crate::chat::events::poll_chat(s, 64);
                    crate::timeline::poll(s, tx);
                });
                rt.frame(1.0 / 60.0);
                assert!(
                    Instant::now() < deadline,
                    "newer switch did not cancel the old window and start the new outline"
                );
                tokio::time::sleep(Duration::from_millis(4)).await;
            }
            let placement = trace.time("next-placement-done").unwrap();
            assert!(trace.time("cancelled-window").unwrap() < placement);
            assert!(
                rt.state
                    .messages
                    .iter()
                    .all(|row| !row.body.contains("First cold transcript"))
            );

            let streaming = tokio::spawn(async move {
                for n in 0..200 {
                    if frames.send(json!({"type":"instance.event","instanceId":"owned","event":{
                        "type":"session.text.delta","data":{"sessionID":"ses-live",
                        "assistantMessageID":"assistant-live","ordinal":0,"delta":format!("{n}")}
                    }})).await.is_err() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(12)).await;
                }
            });
            rt.update(|s, tx| super::super::choose(s, "ses-live".into(), tx));
            let deadline = Instant::now() + Duration::from_secs(2);
            while !rt
                .state
                .messages
                .iter()
                .any(|row| row.body.contains("Streaming transcript prefix"))
            {
                rt.update(|s, tx| {
                    super::super::poll(s, tx);
                    crate::chat::events::poll_chat(s, 64);
                    crate::timeline::poll(s, tx);
                });
                assert!(
                    Instant::now() < deadline,
                    "continuous streaming starved the first usable history prefix"
                );
                tokio::time::sleep(Duration::from_millis(4)).await;
            }
            assert!(
                !streaming.is_finished(),
                "the prefix must paint before streaming stops"
            );
            assert!(
                trace.time("cancelled-outline").unwrap()
                    < trace.time("live-placement-done").unwrap()
            );
            streaming.abort();
        }
    });
}

#[test]
fn cold_empty_session_paints_empty_state_while_stream_is_still_opening() {
    crate::platform::block_on(async {
        let trace = Traces::default();
        let (open_sse, gate) = bounded(1);
        let (backend, _server, frames) = fixture(trace.clone(), Some(gate)).await;
        backend.attest_server().await.unwrap();
        let (state, _) = fixture_state(&backend, false);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
        let start = Instant::now();
        rt.update(|s, tx| super::super::choose(s, "ses-empty".into(), tx));
        while !rt
            .state
            .reader
            .as_ref()
            .is_some_and(crate::chat::reader::Reader::has_empty_preview)
        {
            rt.update(|s, tx| {
                super::super::poll(s, tx);
                crate::chat::events::poll_chat(s, 64);
            });
            assert!(
                start.elapsed() < Duration::from_secs(3),
                "placement-checked empty HTTP window never settled"
            );
            tokio::time::sleep(Duration::from_millis(4)).await;
        }
        assert!(trace.time("sse-open").is_none());
        assert_eq!(trace.count_after("window", start), 1);
        assert!(rt.state.reader.as_ref().unwrap().provisional());
        // Empty preview unlocks first paint/panel reads, but keeps mutation placement gate closed.
        assert!(crate::chat::reader::placement_pending(&rt.state));
        rt.frame(1.0 / 60.0);
        assert!(!crate::shell::panel_reads_deferred(&rt.state));
        assert!(
            rt.accessibility_json()
                .to_string()
                .contains(crate::strings::t("messageSection.empty.title"))
        );

        // Once the stream opens with an invalidating event before the prefetched empty window
        // settles, the live nonempty response replaces the empty preview and clears the mutation gate.
        trace.2.store(1, std::sync::atomic::Ordering::SeqCst);
        let _ = frames
            .send(json!({
                "type": "instance.event",
                "instanceId": "owned",
                "event": {
                    "type": "session.revert.cleared",
                    "data": { "sessionID": "ses-empty" }
                }
            }))
            .await;
        let _ = open_sse.try_send(());
        let deadline = Instant::now() + Duration::from_secs(3);
        while rt.state.messages.is_empty() || crate::chat::reader::placement_pending(&rt.state) {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            assert!(
                Instant::now() < deadline,
                "live nonempty window never replaced empty preview"
            );
            tokio::time::sleep(Duration::from_millis(4)).await;
        }
        assert_eq!(rt.state.messages[0].id, "live-after-empty");
        assert!(!rt.state.reader.as_ref().unwrap().has_empty_preview());
        assert!(!crate::chat::reader::placement_pending(&rt.state));
    });
}
