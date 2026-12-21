use super::*;
use crate::{
    Phase, Screen, State,
    files::test_http::{Http, settle_until, wake_signal},
    init, platform, strings,
};
use rune::{Cx, El, Env, Key, KeyEvent, Mods, Runtime, TouchPhase, Tx};
use rune_theme_codenomad::shell::{CONTEXT_METER_KEY, context_inspector as theme};
use serde_json::json;

fn english(s: &State, cx: &mut Cx<State>) -> El {
    strings::with_locale("en", || crate::view(s, cx))
}

fn hebrew(s: &State, cx: &mut Cx<State>) -> El {
    strings::with_locale("he", || crate::view(s, cx))
}

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
}

fn chat_state(backend: Backend, wake: rune::Waker) -> State {
    let mut s = init();
    s.wake = wake;
    s.screen = Screen::Chat { launcher: None };
    s.phase = Phase::Ready;
    s.chat_title = "Active conversation".into();
    s.transcript_display.messages.seed_backend(backend);
    s.messages.push(
        crate::history::decode_message(&json!({
            "id": "m-1",
            "type": "assistant",
            "time": { "completed": 1 },
            "tokens": { "input": 18, "output": 10 },
            "cost": 0.0,
            "content": [{ "type": "text", "text": "Reply" }]
        }))
        .unwrap()
        .into(),
    );
    s
}

fn sample_usage(session_id: &str, limit: u64) -> serde_json::Value {
    json!({
        "sessionId": session_id,
        "throughSeq": 12,
        "compacted": true,
        "compactionCount": 2,
        "estimatedTotal": 42000,
        "window": {
            "measured": 41500,
            "limit": limit,
            "compactionTrigger": 180000,
            "reserve": 20000,
            "lastOutput": 1200,
            "lastReasoning": 300
        },
        "cache": {
            "last": { "input": 1000, "cacheRead": 39000, "cacheWrite": 1500 },
            "session": { "input": 8000, "cacheRead": 120000, "cacheWrite": 9000 },
            "misses": 3
        },
        "buckets": [
            { "id": "files", "tokens": 15000, "count": 4 },
            { "id": "future_category", "tokens": 500, "count": 1 }
        ],
        "steps": [
            { "seq": 10, "prompt": 30000, "delta": 30000 },
            { "seq": 12, "prompt": 25000, "delta": -5000 }
        ]
    })
}

fn empty_usage(session_id: &str) -> serde_json::Value {
    json!({
        "sessionId": session_id,
        "throughSeq": 0,
        "compacted": false,
        "compactionCount": 0,
        "estimatedTotal": 0,
        "window": {
            "measured": 0,
            "limit": 0,
            "lastOutput": 0,
            "lastReasoning": 0
        },
        "cache": {
            "last": { "input": 0, "cacheRead": 0, "cacheWrite": 0 },
            "session": { "input": 0, "cacheRead": 0, "cacheWrite": 0 },
            "misses": 0
        },
        "buckets": [],
        "steps": []
    })
}

fn click_key(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt
        .find(key)
        .unwrap_or_else(|| panic!("missing `{key}` in element tree"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

#[test]
fn gauge_never_reads_in_background_and_opens_on_demand_with_focus_return() {
    platform::block_on(async {
        let http = Http::new().await;
        let (wake, notify) = wake_signal();
        let state = chat_state(http.backend.clone(), wake);
        let mut rt = Runtime::new(state, english, (1280.0, 800.0), Env::new(true, 1.0));
        rt.on_key = Some(crate::shell::keys);
        rt.poll = Some(|s, _, tx| crate::shell::poll(s, tx));
        settle(&mut rt);

        // Rendering and polling must never trigger background context usage reads.
        http.quiet().await;

        // Gauge values remain intact and expose interactive dialog button semantics.
        let elements = rt.elements();
        let meter = elements
            .iter()
            .find(|el| el.key.as_deref() == Some(CONTEXT_METER_KEY))
            .expect("context-meter mounted");
        assert_eq!(meter.role, "button");
        assert!(meter.help.as_deref().is_some_and(|h| h.contains("28")));

        // Keyboard Enter on focused gauge triggers one explicit on-demand read.
        rt.update(|_, tx| tx.focus(CONTEXT_METER_KEY, true));
        settle(&mut rt);
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        settle(&mut rt);
        assert!(is_open(&rt.state));
        assert!(crate::shell::shortcuts::modal_open(&rt.state));

        let req = http.accept().await;
        assert!(
            req.header
                .starts_with("GET /api/workspaces/owned/sessions/session/context/usage HTTP/"),
            "unexpected request: {}",
            req.header
        );
        req.reply(200, sample_usage("session", 200_000)).await;

        settle_until(&notify, "context usage loaded", || {
            let mut tx = Tx::default();
            crate::shell::poll(&mut rt.state, &mut tx);
            rt.state.shell.context_inspector.data.is_some()
        })
        .await;
        settle(&mut rt);

        let a11y = rt.accessibility_json().to_string();
        assert!(a11y.contains("Measured last prompt"), "{a11y}");
        assert!(a11y.contains("41,500"), "{a11y}");
        assert!(a11y.contains("Estimated breakdown"), "{a11y}");
        assert!(a11y.contains("42,000"), "{a11y}");
        assert!(a11y.contains("Files"), "{a11y}");
        assert!(a11y.contains("future_category"), "{a11y}");
        assert!(a11y.contains("2 compactions"), "{a11y}");
        assert!(a11y.contains("-5K"), "{a11y}");

        // Escape closes the dialog and restores focus to the gauge trigger.
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        settle(&mut rt);
        assert!(!is_open(&rt.state));
        assert_eq!(rt.presented_focus_key(), Some(CONTEXT_METER_KEY));

        // No further background requests after closing.
        http.quiet().await;
    });
}

#[test]
fn closing_or_cancelling_aborts_visible_read_and_isolates_late_replies_across_session_and_backend()
{
    platform::block_on(async {
        let http_a = Http::new().await;
        let http_b = Http::new().await;
        let (wake, _notify) = wake_signal();
        let state = chat_state(http_a.backend.clone(), wake);
        let mut rt = Runtime::new(state, english, (1280.0, 800.0), Env::new(true, 1.0));
        rt.on_key = Some(crate::shell::keys);
        rt.poll = Some(|s, _, tx| crate::shell::poll(s, tx));
        settle(&mut rt);

        // Open and verify explicit Cancel stops the in-flight request cleanly.
        click_key(&mut rt, CONTEXT_METER_KEY);
        let req1 = http_a.accept().await;
        assert!(rt.state.shell.context_inspector.is_loading());
        click_key(&mut rt, theme::CANCEL_KEY);
        req1.disconnected().await;
        assert!(!rt.state.shell.context_inspector.is_loading());
        assert!(rt.find("context-inspector-cancelled").is_some());

        // Start a fresh read via Retry, then switch session before reply arrives.
        click_key(&mut rt, theme::RETRY_KEY);
        let req2 = http_a.accept().await;
        let mut next_session = http_a.backend.clone();
        next_session.session = "session-b".into();
        rt.update(|s, tx| {
            s.transcript_display.messages.seed_backend(next_session);
            crate::shell::poll(s, tx);
        });
        settle(&mut rt);
        assert!(!is_open(&rt.state), "session switch must dismiss inspector");
        req2.disconnected().await;

        // Open on session-b, switch to a different backend while loading, and ensure no cross-backend leak.
        click_key(&mut rt, CONTEXT_METER_KEY);
        let req3 = http_a.accept().await;
        assert!(
            req3.header.contains("/sessions/session-b/context/usage"),
            "{}",
            req3.header
        );
        rt.update(|s, tx| {
            s.transcript_display
                .messages
                .seed_backend(http_b.backend.clone());
            crate::shell::poll(s, tx);
        });
        settle(&mut rt);
        assert!(!is_open(&rt.state), "backend switch must dismiss inspector");
        req3.disconnected().await;
        assert!(rt.state.shell.context_inspector.data.is_none());
    });
}

#[test]
fn distinguishes_unavailable_capability_from_empty_session_and_unknown_limit_and_safe_errors() {
    platform::block_on(async {
        let http = Http::new().await;
        let (wake, notify) = wake_signal();
        let state = chat_state(http.backend.clone(), wake);
        let mut rt = Runtime::new(state, english, (1280.0, 800.0), Env::new(true, 1.0));
        rt.on_key = Some(crate::shell::keys);
        rt.poll = Some(|s, _, tx| crate::shell::poll(s, tx));
        settle(&mut rt);

        // 1. 501 Unsupported -> dedicated capability-absent state (distinct from empty).
        click_key(&mut rt, CONTEXT_METER_KEY);
        let req = http.accept().await;
        req.reply(
            501,
            json!({ "error": "raw-internal-501", "code": "unsupported" }),
        )
        .await;
        settle_until(&notify, "501 settled", || {
            let mut tx = Tx::default();
            crate::shell::poll(&mut rt.state, &mut tx);
            !rt.state.shell.context_inspector.is_loading()
        })
        .await;
        settle(&mut rt);
        assert!(rt.find("context-inspector-unavailable").is_some());
        assert!(rt.find("context-inspector-empty").is_none());
        let a11y_unavail = rt.accessibility_json().to_string();
        assert!(!a11y_unavail.contains("raw-internal-501"), "{a11y_unavail}");

        // 2. Refresh returning empty usage -> distinct empty state.
        click_key(&mut rt, theme::REFRESH_KEY);
        let req = http.accept().await;
        req.reply(200, empty_usage("session")).await;
        settle_until(&notify, "empty settled", || {
            let mut tx = Tx::default();
            crate::shell::poll(&mut rt.state, &mut tx);
            !rt.state.shell.context_inspector.is_loading()
        })
        .await;
        settle(&mut rt);
        assert!(rt.find("context-inspector-empty").is_some());
        assert!(rt.find("context-inspector-unavailable").is_none());

        // 2b. A failure after an empty snapshot shows the error state (never all-zero cards),
        // and retrying clears the previous error immediately while loading.
        click_key(&mut rt, theme::REFRESH_KEY);
        let req = http.accept().await;
        req.reply(500, json!({ "error": "SECRET_EMPTY_FOLLOWUP" }))
            .await;
        settle_until(&notify, "error after empty settled", || {
            let mut tx = Tx::default();
            crate::shell::poll(&mut rt.state, &mut tx);
            !rt.state.shell.context_inspector.is_loading()
        })
        .await;
        settle(&mut rt);
        assert!(rt.find("context-inspector-error").is_some());
        assert!(rt.find("context-inspector-window-section").is_none());
        assert!(
            !rt.accessibility_json()
                .to_string()
                .contains("SECRET_EMPTY_FOLLOWUP")
        );

        // 3. Refresh returning limit == 0 -> clears previous error on relaunch, shows unknown limit.
        click_key(&mut rt, theme::REFRESH_KEY);
        assert!(rt.state.shell.context_inspector.error.is_none());
        assert!(rt.find("context-inspector-error").is_none());
        let req = http.accept().await;
        req.reply(200, sample_usage("session", 0)).await;
        settle_until(&notify, "unknown limit settled", || {
            let mut tx = Tx::default();
            crate::shell::poll(&mut rt.state, &mut tx);
            !rt.state.shell.context_inspector.is_loading()
        })
        .await;
        settle(&mut rt);
        assert!(rt.find("context-inspector-window-progress").is_none());
        let a11y_unknown = rt.accessibility_json().to_string();
        assert!(a11y_unknown.contains("Unknown"), "{a11y_unknown}");

        // 4. 500 server error surfaces safe localized message without leaking upstream text.
        click_key(&mut rt, theme::REFRESH_KEY);
        let req = http.accept().await;
        req.reply(500, json!({ "error": "SECRET_INTERNAL_STACKTRACE" }))
            .await;
        settle_until(&notify, "error settled", || {
            let mut tx = Tx::default();
            crate::shell::poll(&mut rt.state, &mut tx);
            !rt.state.shell.context_inspector.is_loading()
        })
        .await;
        settle(&mut rt);
        assert!(rt.find("context-inspector-error").is_some());
        let a11y_err = rt.accessibility_json().to_string();
        assert!(
            !a11y_err.contains("SECRET_INTERNAL_STACKTRACE"),
            "{a11y_err}"
        );
    });
}

#[test]
fn rtl_and_touch_mobile_inspector_opens_and_closes_accessibly() {
    platform::block_on(async {
        let http = Http::new().await;
        let (wake, notify) = wake_signal();
        let state = chat_state(http.backend.clone(), wake);
        let mut rt = Runtime::new(state, hebrew, (360.0, 640.0), Env::new(true, 1.0));
        rt.on_key = Some(crate::shell::keys);
        rt.poll = Some(|s, _, tx| crate::shell::poll(s, tx));
        rt.set_touch_controls(true);
        rt.update(|s, _| s.shell.touch_override = true);
        settle(&mut rt);

        let (mx, my) = rt.find(CONTEXT_METER_KEY).expect("touch context meter");
        rt.touch(1, TouchPhase::Started, mx, my, 0.1);
        rt.touch(1, TouchPhase::Ended, mx, my, 0.12);
        settle(&mut rt);
        assert!(rt.touch_controls(), "touch tap must keep touch mode active");
        assert!(is_open(&rt.state));

        let req = http.accept().await;
        req.reply(200, sample_usage("session", 200_000)).await;
        settle_until(&notify, "hebrew mobile loaded", || {
            let mut tx = Tx::default();
            crate::shell::poll(&mut rt.state, &mut tx);
            rt.state.shell.context_inspector.data.is_some()
        })
        .await;
        settle(&mut rt);

        let dlg = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some(theme::DIALOG_KEY))
            .expect("dialog mounted on mobile RTL");
        assert_eq!(dlg.role, "dialog");
        let a11y = rt.accessibility_json().to_string();
        assert!(a11y.contains("future_category"), "{a11y}");
        assert!(a11y.contains("-5K"), "{a11y}");
        assert!(rt.find(theme::STEPS_PROMPT_CHART_KEY).is_some());
        assert!(rt.find(theme::STEPS_DELTA_CHART_KEY).is_some());

        let (cx, cy) = rt.find(theme::CLOSE_KEY).expect("touch close button");
        rt.touch(2, TouchPhase::Started, cx, cy, 0.2);
        rt.touch(2, TouchPhase::Ended, cx, cy, 0.22);
        settle(&mut rt);
        assert!(
            !is_open(&rt.state),
            "touch tap on close must dismiss dialog"
        );
    });
}

fn sample_usage_struct(session_id: &str) -> SessionContextUsage {
    SessionContextUsage {
        session_id: session_id.into(),
        through_seq: 1,
        compacted: false,
        compaction_count: 0,
        estimated_total: 999,
        window: codenomad_client::context_usage::ContextWindow {
            measured: 999,
            limit: 1000,
            compaction_trigger: None,
            reserve: None,
            last_output: 10,
            last_reasoning: 0,
        },
        cache: codenomad_client::context_usage::ContextCache {
            last: codenomad_client::context_usage::CacheTokens {
                input: 0,
                cache_read: 0,
                cache_write: 0,
            },
            session: codenomad_client::context_usage::CacheTokens {
                input: 0,
                cache_read: 0,
                cache_write: 0,
            },
            misses: 0,
        },
        buckets: vec![],
        steps: vec![],
    }
}

#[test]
fn late_buffered_reply_from_stale_session_or_generation_is_discarded() {
    platform::block_on(async {
        let http = Http::new().await;
        let (wake, _notify) = wake_signal();
        let mut s = chat_state(http.backend.clone(), wake);
        let mut tx = Tx::default();

        // Bind open inspector to `session`.
        s.shell.context_inspector.open = true;
        s.shell.context_inspector.scope = Some(s.input_scope.clone());
        s.shell.context_inspector.bound = Some(http.backend.clone());
        s.shell.context_inspector.generation = 2;

        // Inject an already-buffered late reply from an older generation (1).
        let (cancel, _cancel_rx) = bounded(1);
        let (out_tx, rx) = bounded(1);
        let stale_usage = sample_usage_struct("session");
        out_tx.try_send(Ok(stale_usage.clone())).unwrap();
        s.shell.context_inspector.in_flight = Some(Flight {
            generation: 1,
            backend: http.backend.clone(),
            cancel,
            rx,
        });
        assert!(!poll(&mut s, &mut tx));
        assert!(s.shell.context_inspector.data.is_none());

        // Inject a buffered reply whose session_id mismatches the active session.
        let (cancel2, _cancel_rx2) = bounded(1);
        let (out_tx2, rx2) = bounded(1);
        let mut wrong_session_backend = http.backend.clone();
        wrong_session_backend.session = "other-session".into();
        out_tx2.try_send(Ok(stale_usage)).unwrap();
        s.shell.context_inspector.in_flight = Some(Flight {
            generation: 2,
            backend: wrong_session_backend,
            cancel: cancel2,
            rx: rx2,
        });
        assert!(!poll(&mut s, &mut tx));
        assert!(s.shell.context_inspector.data.is_none());
    });
}

#[test]
fn cancel_and_escape_never_retain_state_across_target_changes_or_guards() {
    platform::block_on(async {
        let http = Http::new().await;
        let (wake, _notify) = wake_signal();
        let mut s = chat_state(http.backend.clone(), wake);
        let mut tx = Tx::default();

        // Open on `session` with populated data, then switch active target before Cancel runs.
        open(&mut s, &mut tx);
        let req1 = http.accept().await;
        s.shell.context_inspector.data = Some(sample_usage_struct("session"));
        let mut other = http.backend.clone();
        other.session = "session-other".into();
        s.transcript_display.messages.seed_backend(other);

        // Stale target is hidden immediately and Cancel wipes every field without keeping old data.
        assert!(!is_open(&s));
        assert!(overlay(&s).is_none());
        cancel_read(&mut s, &mut tx);
        req1.disconnected().await;
        assert!(!s.shell.context_inspector.open);
        assert!(s.shell.context_inspector.bound.is_none());
        assert!(s.shell.context_inspector.data.is_none());
        assert!(s.shell.context_inspector.error.is_none());
        assert!(!s.shell.context_inspector.cancelled);
        assert!(s.shell.context_inspector.return_focus.is_none());

        // Reopen on `session-other`, then simulate Escape after target drift: wipes all state.
        open(&mut s, &mut tx);
        let req2 = http.accept().await;
        s.shell.context_inspector.data = Some(sample_usage_struct("session-other"));
        s.shell.context_inspector.info_open = true;
        s.transcript_display
            .messages
            .seed_backend(http.backend.clone());
        assert!(!handle_key(
            &mut s,
            &KeyEvent {
                key: Key::Escape,
                mods: Mods::default(),
            },
            &mut tx,
        ));
        req2.disconnected().await;
        assert!(!s.shell.context_inspector.open);
        assert!(s.shell.context_inspector.bound.is_none());
        assert!(s.shell.context_inspector.data.is_none());
        assert!(!s.shell.context_inspector.info_open);
        assert!(s.shell.context_inspector.return_focus.is_none());

        // Schedule sessions are never admitted as active ordinary read targets.
        let mut schedule = http.backend.clone();
        schedule.session = "ses_cn_schedule_daily".into();
        s.transcript_display.messages.seed_backend(schedule);
        assert!(!can_open(&s));

        // When a workspace is mounted without an active session, reads stay blocked.
        s.transcript_display
            .messages
            .seed_backend(http.backend.clone());
        assert!(can_open(&s));
        s.workspace = Some(crate::workspace::Ui::new());
        assert!(!can_open(&s));
        s.workspace = None;
        assert!(can_open(&s));

        // A higher modal (auth/pairing) blocks opening and prevents publishing a buffered reply.
        crate::chat::authentication::expired(
            &mut s,
            codenomad_client::transport::Authentication {
                backend: http.backend.clone(),
                confirmed: true,
            },
        );
        assert!(blocked_by_higher_modal(&s));
        assert!(!can_open(&s));
        let (cancel, _cancel_rx) = bounded(1);
        let (out_tx, rx) = bounded(1);
        out_tx.try_send(Ok(sample_usage_struct("session"))).unwrap();
        s.shell.context_inspector.open = true;
        s.shell.context_inspector.scope = Some(s.input_scope.clone());
        s.shell.context_inspector.bound = Some(http.backend.clone());
        s.shell.context_inspector.generation = 1;
        s.shell.context_inspector.in_flight = Some(Flight {
            generation: 1,
            backend: http.backend.clone(),
            cancel,
            rx,
        });
        assert!(overlay(&s).is_none());
        assert!(poll(&mut s, &mut tx));
        assert!(!s.shell.context_inspector.open);
        assert!(s.shell.context_inspector.data.is_none());
        assert!(s.shell.context_inspector.error.is_none());
    });
}
