use crate::{
    Phase, State,
    backend::Backend,
    catalog::{Project, Session},
    content::{Part, Reasoning, ReasoningEvent, Text, TextEvent, TextProvenance},
    history::Row,
    platform::storage::Store,
    transport::Event,
    workspace::Ui,
};
use codenomad_client::{Sender, bounded, http::Http};
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

const RESIDENT_ROWS: usize = 2048;

fn make_backend(session: &str) -> Backend {
    Backend {
        client: Http::new().expect("http client"),
        base: "http://127.0.0.1:9/".into(),
        workspace: "ws-rune-android".into(),
        session: session.into(),
        client_id: "bench-co10".into(),
        session_directory: None,
        fresh_mode: false,
    }
}

fn build_long_session_rows(count: usize) -> Vec<Row> {
    let mut rows = Vec::with_capacity(count);
    for i in 0..count {
        let id = format!("msg-{i:04}");
        if i % 3 == 0 {
            let msg = crate::history::decode_message(&serde_json::json!({
                "id": id,
                "type": "user",
                "text": format!(
                    "Turn {i}: check composer typing latency in Rune Android while streaming reasoning.\n\n```rust\nfn turn_{i}(x: usize) -> usize {{ x + {i} }}\n```"
                ),
            }))
            .expect("decode user message");
            rows.push(Arc::new(msg));
        } else {
            let is_last = i + 1 == count;
            let reasoning_text = format!(
                "**Inspecting step {i}**\n\nChecking composer input path, virtual rows, and streaming updates for step {i}. Verifying layout invariants and draft persistence behavior."
            );
            let mut content = vec![
                serde_json::json!({
                    "type": "tool",
                    "id": format!("call-read-{i}"),
                    "name": "read",
                    "state": {
                        "status": "completed",
                        "input": { "filePath": format!("packages/rune-app/src/mod_{}.rs", i % 32) },
                        "output": format!("// line 1..40 of mod_{}.rs\npub fn run() {{}}\n", i % 32),
                        "time": {
                            "start": 1_700_000_000_100u64 + (i as u64) * 1000,
                            "end": 1_700_000_000_200u64 + (i as u64) * 1000,
                        }
                    }
                }),
                serde_json::json!({
                    "type": "tool",
                    "id": format!("call-grep-{i}"),
                    "name": "grep",
                    "state": {
                        "status": "completed",
                        "input": { "pattern": format!("pattern_{i}") },
                        "output": format!("src/a.rs:{i}: match\n"),
                        "time": {
                            "start": 1_700_000_000_200u64 + (i as u64) * 1000,
                            "end": 1_700_000_000_300u64 + (i as u64) * 1000,
                        }
                    }
                }),
            ];
            if i % 2 == 1 && !is_last {
                content.push(serde_json::json!({
                    "type": "text",
                    "text": format!(
                        "Completed analysis for step {i}.\n\n```rust\nlet latency_ms = {i};\nassert!(latency_ms < 16);\n```\n\nNext we inspect the composer and transcript memoization boundaries."
                    ),
                }));
            }
            let mut msg = crate::history::decode_message(&serde_json::json!({
                "id": id,
                "type": "assistant",
                "time": {
                    "created": 1_700_000_000_000u64 + (i as u64) * 1000,
                    "completed": (!is_last).then_some(1_700_000_000_500u64 + (i as u64) * 1000),
                },
                "content": content,
            }))
            .expect("decode assistant message");
            let units = reasoning_text.encode_utf16().count();
            msg.parts.insert(
                0,
                Part::Reasoning(Reasoning {
                    part_index: Some(0),
                    run_ordinal: None,
                    ordinal: 0,
                    text: reasoning_text,
                    units,
                    retained_units: units,
                    provenance: if is_last {
                        TextProvenance::Live
                    } else {
                        TextProvenance::Closed
                    },
                    bounded: false,
                    created: Some(1_700_000_000_000 + (i as u64) * 1000),
                    completed: (!is_last).then_some(1_700_000_000_500 + (i as u64) * 1000),
                }),
            );
            if is_last {
                msg.completed = false;
                msg.parts.push(Part::Text(Text::new(
                    None,
                    "Streaming response in progress...\n\n```rust\nlet active = true;\n```".into(),
                    TextProvenance::Live,
                )));
            }
            msg.usage = Some(crate::content::Usage {
                input: 120_000 + (i as u64) * 10,
                output: 1_200,
                reasoning: 800,
                cache_read: 40_000,
                cache_write: 2_000,
                cost: 0.0,
            });
            rows.push(Arc::new(msg));
        }
    }
    rows
}

struct BenchFixture {
    state: State,
    incoming_tx: Sender<Event>,
    temp_dir: std::path::PathBuf,
}

impl Drop for BenchFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.temp_dir);
    }
}

fn build_fixture() -> BenchFixture {
    let temp_dir = std::env::temp_dir().join(format!(
        "co10-bench-{}",
        codenomad_client::http::client_id().unwrap()
    ));
    std::fs::create_dir_all(&temp_dir).expect("create bench dir");
    let store = crate::platform::block_on(Store::open(temp_dir.join("rune"))).expect("open store");

    let mut s = crate::init();
    let mut ui = Ui::new();
    ui.fixture_primary_store(store);

    let mut l = crate::launcher::Launcher::fixture();
    l.connection = Some(make_backend(""));
    l.server_id = Some("local".into());
    s.screen = crate::Screen::Chat {
        launcher: Some(Box::new(l)),
    };
    s.workspace = Some(ui);

    // Populate 8 workspace tabs with realistic drafts (~48 KB total strings across tabs).
    let mut tx_init = rune::Tx::default();
    for tab_idx in 0..8 {
        if tab_idx > 0 {
            crate::workspace::new_tab(&mut s, &mut tx_init);
        }
        crate::workspace::opened(
            &mut s,
            &Project {
                id: format!("ws-{tab_idx}"),
                path: format!("/projects/workspace-{tab_idx}"),
                temporary: false,
            },
        );
        for draft_idx in 0..4 {
            let sid = if tab_idx == 0 && draft_idx == 0 {
                "ses-rune-android".to_owned()
            } else {
                format!("ses-tab{tab_idx}-draft{draft_idx}")
            };
            let b = make_backend(&sid);
            let _ = crate::workspace::bound(&mut s, &b);
            s.draft = rune::edit::TextEdit::new(format!(
                "Draft context for tab {tab_idx} session {draft_idx}: {}",
                "benchmark draft payload with realistic prose and paths. ".repeat(24)
            ));
            crate::workspace::draft_changed(&mut s, &mut tx_init);
        }
    }
    // Switch back to tab 0 and bind the active Rune android session in Chat screen.
    crate::workspace::select_index(&mut s, 0, &mut tx_init);
    let backend = make_backend("ses-rune-android");
    let mut l = crate::launcher::Launcher::fixture();
    l.pending = false;
    l.connection = Some(backend.clone());
    l.server_id = Some("local".into());
    l.project = Some(Project {
        id: "ws-0".into(),
        path: "/projects/workspace-0".into(),
        temporary: false,
    });
    l.sessions = (0..40)
        .map(|i| Session {
            id: if i == 0 {
                "ses-rune-android".into()
            } else {
                format!("ses-list-{i:02}")
            },
            title: if i == 0 {
                "Rune android".into()
            } else {
                format!("Session {i}")
            },
        })
        .collect();
    s.screen = crate::Screen::Chat {
        launcher: Some(Box::new(l)),
    };
    let _ = crate::workspace::bound(&mut s, &backend);
    let _ = crate::settings::poll(&mut s, &mut tx_init);
    crate::settings::fixture_transcript(&mut s, serde_json::json!({}));
    crate::settings::fixture_state(&mut s, serde_json::json!({}));
    s.chat_title = "Rune android".into();
    s.messages = build_long_session_rows(RESIDENT_ROWS);
    s.phase = Phase::Streaming;
    s.revision = 1;
    let (tx, rx) = bounded(512);
    s.incoming = Some(rx);
    crate::timeline::structure_changed(&mut s);

    BenchFixture {
        state: s,
        incoming_tx: tx,
        temp_dir,
    }
}

fn stats_ms(samples: &mut [f64]) -> (f64, f64, f64) {
    samples.sort_by(|a, b| a.total_cmp(b));
    let n = samples.len();
    let p50 = samples[n / 2];
    let p95 = samples[(n * 95) / 100];
    let max = samples[n - 1];
    (p50, p95, max)
}

#[test]
fn co10_micro_benchmark_typing_and_scroll_breakdown() {
    let mut fixture = build_fixture();

    // 1. Measure individual hotspots directly before constructing Runtime.
    let mut groups_ms = Vec::with_capacity(20);
    for _ in 0..20 {
        let t0 = Instant::now();
        let _ = crate::transcript::rows(&fixture.state, false);
        groups_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    let (g50, g95, gmax) = stats_ms(&mut groups_ms);

    let mut draft_ms = Vec::with_capacity(30);
    let mut tx_dummy = rune::Tx::default();
    for i in 0..30 {
        fixture
            .state
            .draft
            .insert(if i % 2 == 0 { "a" } else { "b" });
        let t0 = Instant::now();
        crate::workspace::draft_changed(&mut fixture.state, &mut tx_dummy);
        draft_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    let (d50, d95, dmax) = stats_ms(&mut draft_ms);

    let mut budget_ms = Vec::with_capacity(20);
    for _ in 0..20 {
        let t0 = Instant::now();
        crate::workspace::enforce_memory_budget(&mut fixture.state);
        budget_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    let (b50, b95, bmax) = stats_ms(&mut budget_ms);

    let last_id = format!("msg-{:04}", RESIDENT_ROWS - 1);
    let mut stream_event_ms = Vec::with_capacity(30);
    for i in 0..30 {
        fixture
            .incoming_tx
            .try_send(Event::Reasoning(
                last_id.clone(),
                ReasoningEvent::Delta {
                    ordinal: 0,
                    text: format!(" token_{i}"),
                },
            ))
            .unwrap();
        let t0 = Instant::now();
        let _ = crate::chat::events::poll_chat(&mut fixture.state, 64);
        stream_event_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    let (r50, r95, rmax) = stats_ms(&mut stream_event_ms);

    eprintln!(
        "\n=== CO10 HOTSPOTS ({RESIDENT_ROWS} rows, 8 tabs w/ drafts) ===\n\
         transcript::rows (Groups::project): p50={g50:.3}ms  p95={g95:.3}ms  max={gmax:.3}ms\n\
         workspace::draft_changed (stage)  : p50={d50:.3}ms  p95={d95:.3}ms  max={dmax:.3}ms\n\
         enforce_memory_budget             : p50={b50:.3}ms  p95={b95:.3}ms  max={bmax:.3}ms\n\
         poll_chat (Reasoning::Delta)      : p50={r50:.3}ms  p95={r95:.3}ms  max={rmax:.3}ms"
    );

    // 2. End-to-end Runtime measurements (keystroke frames idle, keystroke frames + streaming, scroll poll commits).
    let state = std::mem::replace(&mut fixture.state, crate::init());
    let incoming_tx = fixture.incoming_tx.clone();
    static VIEW_US_TOTAL: AtomicUsize = AtomicUsize::new(0);
    static VIEW_CALLS: AtomicUsize = AtomicUsize::new(0);
    fn timed_view(s: &State, cx: &mut rune::Cx<State>) -> rune::El {
        let t0 = Instant::now();
        let el = crate::view(s, cx);
        VIEW_US_TOTAL.fetch_add(t0.elapsed().as_micros() as usize, Ordering::Relaxed);
        VIEW_CALLS.fetch_add(1, Ordering::Relaxed);
        el
    }
    let mut rt = Runtime::new(state, timed_view, (1440.0, 900.0), Env::new(true, 1.0));
    rt.check_live_only(false);
    static POLL_TRUE_COUNT: AtomicUsize = AtomicUsize::new(0);
    fn counted_poll(s: &mut State, now: f64, tx: &mut rune::Tx) -> bool {
        let changed = crate::poll(s, now, tx);
        if changed {
            POLL_TRUE_COUNT.fetch_add(1, Ordering::Relaxed);
        }
        changed
    }
    rt.poll = Some(counted_poll);
    for _ in 0..5 {
        rt.frame(0.016);
    }
    // Focus composer.
    let (cx, cy) = rt.find("composer").unwrap_or_else(|| {
        let keys: Vec<_> = rt
            .elements()
            .into_iter()
            .filter_map(|e| e.key)
            .take(40)
            .collect();
        panic!(
            "composer bounds missing: is_launcher={} phase={:?} msgs={} keys={keys:?}",
            rt.state.screen.is_launcher(),
            rt.state.phase == Phase::Streaming,
            rt.state.messages.len()
        );
    });
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(0.016);
    assert!(rt.state.draft.focused, "composer must be focused");

    // The unreachable backend fails the startup reads in wall-clock time. Each failure is a
    // legitimate commit, so let them all land before counting the ones typing causes.
    let deadline = Instant::now() + Duration::from_secs(30);
    while crate::settings::fixture_refreshing(&rt.state)
        || crate::shell::direct::fixture_loading(&rt.state)
    {
        assert!(Instant::now() < deadline, "startup reads must settle");
        std::thread::sleep(Duration::from_millis(10));
        rt.frame(0.016);
    }

    // Scenario A: 30 keystrokes while idle (no incoming streaming deltas).
    let initial_draft_len = rt.state.draft.text.len();
    POLL_TRUE_COUNT.store(0, Ordering::Relaxed);
    VIEW_US_TOTAL.store(0, Ordering::Relaxed);
    VIEW_CALLS.store(0, Ordering::Relaxed);
    let mut idle_key_ms = Vec::with_capacity(30);
    let mut idle_dispatch_ms = Vec::with_capacity(30);
    for i in 0..30 {
        let ch = ((b'a' + (i % 26) as u8) as char).to_string();
        let t0 = Instant::now();
        rt.key(KeyEvent {
            key: Key::Text(ch),
            mods: Mods::default(),
        });
        idle_dispatch_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        rt.frame(0.016);
        idle_key_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    let idle_polls_true = POLL_TRUE_COUNT.load(Ordering::Relaxed);
    let idle_view_avg_ms = (VIEW_US_TOTAL.load(Ordering::Relaxed) as f64 / 1000.0)
        / VIEW_CALLS.load(Ordering::Relaxed).max(1) as f64;
    let idle_view_calls = VIEW_CALLS.load(Ordering::Relaxed);
    let (ik50, ik95, ikmax) = stats_ms(&mut idle_key_ms);
    let (id50, _, _) = stats_ms(&mut idle_dispatch_ms);

    // Scenario B: 30 keystrokes while streaming reasoning + text deltas arrive every frame.
    POLL_TRUE_COUNT.store(0, Ordering::Relaxed);
    VIEW_US_TOTAL.store(0, Ordering::Relaxed);
    VIEW_CALLS.store(0, Ordering::Relaxed);
    let mut stream_key_ms = Vec::with_capacity(30);
    for i in 0..30 {
        let _ = incoming_tx.try_send(Event::Reasoning(
            last_id.clone(),
            ReasoningEvent::Delta {
                ordinal: 0,
                text: format!(" stream_thought_{i}"),
            },
        ));
        let _ = incoming_tx.try_send(Event::Text(
            last_id.clone(),
            TextEvent::Delta {
                ordinal: Some(0),
                text: format!(" word_{i}"),
            },
        ));
        let ch = ((b'a' + (i % 26) as u8) as char).to_string();
        let t0 = Instant::now();
        rt.key(KeyEvent {
            key: Key::Text(ch),
            mods: Mods::default(),
        });
        rt.frame(0.016);
        stream_key_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    let stream_polls_true = POLL_TRUE_COUNT.load(Ordering::Relaxed);
    let stream_view_avg_ms = (VIEW_US_TOTAL.load(Ordering::Relaxed) as f64 / 1000.0)
        / VIEW_CALLS.load(Ordering::Relaxed).max(1) as f64;
    let stream_view_calls = VIEW_CALLS.load(Ordering::Relaxed);
    let (sk50, sk95, skmax) = stats_ms(&mut stream_key_ms);

    // Scenario C: Scroll transcript with 16 wheel frames and count how many polls return true.
    let (hx, hy) = rt.find("history").expect("history viewport");
    rt.frame(0.016);
    POLL_TRUE_COUNT.store(0, Ordering::Relaxed);
    VIEW_US_TOTAL.store(0, Ordering::Relaxed);
    VIEW_CALLS.store(0, Ordering::Relaxed);
    let mut scroll_ms = Vec::with_capacity(16);
    for _ in 0..16 {
        let t0 = Instant::now();
        rt.wheel(hx, hy, 180.0);
        rt.frame(0.016);
        scroll_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    let scroll_polls_true = POLL_TRUE_COUNT.load(Ordering::Relaxed);
    let scroll_view_calls = VIEW_CALLS.load(Ordering::Relaxed);
    let (sc50, sc95, scmax) = stats_ms(&mut scroll_ms);

    eprintln!(
        "\n=== CO10 BENCHMARK ({RESIDENT_ROWS} rows, 8 tabs w/ drafts) ===\n\
         transcript::rows (Groups::project): p50={g50:.3}ms  p95={g95:.3}ms  max={gmax:.3}ms\n\
         workspace::draft_changed (stage)  : p50={d50:.3}ms  p95={d95:.3}ms  max={dmax:.3}ms\n\
         enforce_memory_budget             : p50={b50:.3}ms  p95={b95:.3}ms  max={bmax:.3}ms\n\
         poll_chat (Reasoning::Delta)      : p50={r50:.3}ms  p95={r95:.3}ms  max={rmax:.3}ms\n\
         Keystroke frame (idle, 30x)       : p50={ik50:.3}ms  p95={ik95:.3}ms  max={ikmax:.3}ms  (dispatch_p50={id50:.3}ms, view_avg={idle_view_avg_ms:.3}ms x{idle_view_calls}, poll_true={idle_polls_true}/30)\n\
         Keystroke frame (streaming, 30x)  : p50={sk50:.3}ms  p95={sk95:.3}ms  max={skmax:.3}ms  (view_avg={stream_view_avg_ms:.3}ms x{stream_view_calls}, poll_true={stream_polls_true}/30)\n\
         Scroll frame (16x wheel)          : p50={sc50:.3}ms  p95={sc95:.3}ms  max={scmax:.3}ms  (view_calls={scroll_view_calls}, poll_true={scroll_polls_true}/16)\n"
    );

    // Deterministic regression invariants (independent of host CPU load).
    assert!(
        idle_polls_true <= 2,
        "idle typing must not trigger spurious poll commits (got {idle_polls_true}/30)"
    );
    assert!(
        idle_view_calls >= 30 && idle_view_calls <= 30 + idle_polls_true,
        "each idle desktop keystroke must commit the view at most once (no caret_watch double-commit; got {idle_view_calls} with poll_true={idle_polls_true})"
    );
    assert!(
        scroll_polls_true <= 2,
        "active transcript scroll must debounce reading-line updates (got {scroll_polls_true}/16)"
    );
    assert!(
        scroll_view_calls <= 2,
        "active transcript scroll must not commit the view on every wheel frame (got {scroll_view_calls}/16)"
    );
    assert_eq!(
        rt.state.draft.text.len(),
        initial_draft_len + 60,
        "all 60 typed characters (30 idle + 30 streaming) must be inserted in draft"
    );
    rt.update(crate::workspace::finish);
}

#[test]
fn co10_native_stage_pending_fences_stale_saves_and_persists_on_exit() {
    struct TempGuard(std::path::PathBuf);
    impl Drop for TempGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let dir = TempGuard(std::env::temp_dir().join(format!(
        "co10-stage-fence-{}",
        codenomad_client::http::client_id().unwrap()
    )));
    std::fs::create_dir_all(&dir.0).expect("create stage-fence dir");
    let store = crate::platform::block_on(Store::open(dir.0.join("store"))).unwrap();

    // Admit an older save, then immediately stage a newer edit via stage_pending():
    // the older save must observe the bumped staged_seq and refuse to write stale bytes.
    let stale = br#"{"version":1,"revision":1}"#.to_vec();
    let stale_save = store.start_save(stale);
    store.stage_pending();
    assert!(!crate::platform::block_on(stale_save).unwrap());
    assert_eq!(
        crate::platform::block_on(store.load()).unwrap(),
        None,
        "stage_pending() must fence out an earlier in-flight save"
    );

    // Re-staging identical bytes (as happens across polls with a stashed temporary workspace)
    // must NOT bump staged_seq or fence out an in-flight save for those exact bytes.
    let stashed = br#"{"version":1,"revision":2,"stashed":true}"#.to_vec();
    store.stage(&stashed, &[]);
    let stashed_save = store.start_save(stashed.clone());
    store.stage(&stashed, &[]);
    assert!(crate::platform::block_on(stashed_save).unwrap());
    assert_eq!(
        crate::platform::block_on(store.load()).unwrap(),
        Some(stashed),
        "re-staging identical bytes must not fence out an in-flight save"
    );

    let exit_bytes = br#"{"version":1,"revision":3}"#.to_vec();
    store.save_exit(exit_bytes.clone()).unwrap();
    assert_eq!(
        crate::platform::block_on(store.load()).unwrap(),
        Some(exit_bytes)
    );
}
