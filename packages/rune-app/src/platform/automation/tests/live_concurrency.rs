use super::super::{AutomationBridge, UiTask, WindowDispatcher, snapshot::CapturedTree};
use super::{SyncStateDispatcher, extract_ref, future, never_cancelled, test_identity};
use rune::{Env, Runtime, TextEdit, col, text};
use rune_theme_codenomad::{
    Space, TextRole,
    layout::{self, Layout},
};
use serde_json::json;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

#[test]
fn focus_waits_across_animating_frames_and_concurrent_waits_never_deadlock() {
    let bridge = Arc::new(AutomationBridge::default());
    let identity = test_identity();
    let initial_a11y = rune::rune_json::json!({
        "role": "window",
        "children": [
            { "role": "text-input", "name": "Search", "key": "search-input", "actions": ["focus", "set-value"] }
        ]
    });
    bridge.set_dispatcher(Arc::new(SyncStateDispatcher::with_static_frame(
        bridge.clone(),
        initial_a11y,
        Some("other-control".into()),
    )));
    bridge.mark_ready("win-anim-1".into(), "doc-anim-1".into());

    let inspected = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-anim-1",
            "command": { "action": "inspect" }
        }),
        &identity,
        future(),
        &never_cancelled,
    );
    let input_ref = extract_ref(inspected["snapshot"].as_str().unwrap()).unwrap();

    // Simulate two animation frames carrying old focus followed by the frame where focus lands
    // on `search-input`, plus a concurrent `wait` thread so any lock-order inversion would hang.
    let anim_bridge = bridge.clone();
    let anim_thread = thread::spawn(move || {
        let a11y = rune::rune_json::json!({
            "role": "window",
            "children": [
                { "role": "text-input", "name": "Search", "key": "search-input", "actions": ["focus", "set-value"] }
            ]
        });
        for _ in 0..2 {
            thread::sleep(Duration::from_millis(15));
            anim_bridge.publish_accessibility_frame(&a11y, Some("other-control".into()));
        }
        thread::sleep(Duration::from_millis(15));
        anim_bridge.publish_accessibility_frame(&a11y, Some("search-input".into()));
    });

    let waiter_bridge = bridge.clone();
    let waiter_id = identity.clone();
    let waiter = thread::spawn(move || {
        waiter_bridge.handle_request(
            "developer.execute",
            &json!({
                "runId": "run-test-1",
                "windowId": "main",
                "windowInstance": "win-anim-1",
                "document": "doc-anim-1",
                "command": { "action": "wait", "text": "Search", "gone": false, "timeout": 400 }
            }),
            &waiter_id,
            future(),
            &never_cancelled,
        )
    });

    let typed = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-anim-1",
            "document": "doc-anim-1",
            "command": { "action": "type", "ref": input_ref, "text": "abc", "clear": true }
        }),
        &identity,
        future(),
        &never_cancelled,
    );
    anim_thread.join().unwrap();
    let waited = waiter.join().unwrap();
    assert!(
        typed["value"].is_string(),
        "expected type to return field value after focus settle: {typed}"
    );
    assert_eq!(waited["found"], true);
}

#[test]
fn bridge_repeated_scroll_and_type_read_live_element_state_from_current_frame() {
    static INPUT_DISABLED: AtomicBool = AtomicBool::new(false);
    INPUT_DISABLED.store(false, Ordering::Release);

    fn live_view(_: &crate::State, _: &mut rune::Cx<crate::State>) -> rune::El {
        let mut list = col()
            .key("live-scroll")
            .full_width()
            .remaining()
            .scroll(rune::ScrollSpec::default());
        for i in 0..20 {
            list = list.child(
                text(format!("Item {i}"))
                    .text_role(TextRole::Body)
                    .pad(Space::Xs),
            );
        }
        let field = TextEdit::new("seed");
        let mut input = layout::input(&field).key("live-input").label("Prompt");
        if INPUT_DISABLED.load(Ordering::Acquire) {
            input = input.disabled(true);
        }
        col().full_width().full_height().child(input).child(list)
    }

    struct LiveScrollHarness {
        tx: Mutex<Option<mpsc::Sender<UiTask>>>,
        worker: Mutex<Option<thread::JoinHandle<()>>>,
        scroll_y: Arc<Mutex<f32>>,
    }

    impl LiveScrollHarness {
        fn spawn(bridge: Arc<AutomationBridge>) -> Self {
            let (tx, rx) = mpsc::channel::<UiTask>();
            let scroll_y = Arc::new(Mutex::new(0.0f32));
            let scroll_y_worker = scroll_y.clone();
            let worker = thread::spawn(move || {
                let mut rt = Runtime::new(
                    crate::init(),
                    live_view,
                    (320.0, 200.0),
                    Env::new(true, 1.0),
                );
                rt.frame(0.0);
                // Startup draw happens with no automation demand.
                bridge.on_frame_drawn(&rt);
                while let Ok(task) = rx.recv() {
                    let changed = rt.update_if(|s, tx| task(s, tx));
                    if changed {
                        rt.frame(0.0);
                        let tree = CapturedTree::from_accessibility_json(&rt.accessibility_json())
                            .expect("live tree");
                        if let Some((_, [_, y, _])) = tree.first_scrollable_key() {
                            *scroll_y_worker.lock().unwrap() = y;
                        }
                        bridge.on_frame_drawn(&rt);
                    }
                }
            });
            Self {
                tx: Mutex::new(Some(tx)),
                worker: Mutex::new(Some(worker)),
                scroll_y,
            }
        }
    }

    impl Drop for LiveScrollHarness {
        fn drop(&mut self) {
            self.tx.lock().unwrap().take();
            if let Some(worker) = self.worker.lock().unwrap().take() {
                let _ = worker.join();
            }
        }
    }

    impl WindowDispatcher for LiveScrollHarness {
        fn dispatch(&self, f: UiTask) -> bool {
            self.tx
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|tx| tx.send(f).is_ok())
        }
    }

    let bridge = Arc::new(AutomationBridge::default());
    let identity = test_identity();
    let harness = Arc::new(LiveScrollHarness::spawn(bridge.clone()));
    bridge.set_dispatcher(harness.clone());
    bridge.mark_ready("win-live-scroll".into(), "doc-live-scroll".into());

    // First inspect wakes the idle window on demand and captures live refs.
    let inspected = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-live-scroll",
            "command": { "action": "inspect" }
        }),
        &identity,
        future(),
        &never_cancelled,
    );
    let snap = inspected["snapshot"].as_str().expect("snapshot text");
    let item_line = snap
        .lines()
        .find(|line| line.contains("Item 0"))
        .expect("Item 0 in snapshot");
    let item_ref = extract_ref(item_line).expect("item ref");
    let input_line = snap
        .lines()
        .find(|line| line.contains("Prompt"))
        .expect("Prompt input in snapshot");
    let input_ref = extract_ref(input_line).expect("input ref");

    // Two consecutive scroll calls on the same ref without a second inspect must advance twice.
    let first_scroll = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-live-scroll",
            "document": "doc-live-scroll",
            "command": { "action": "scroll", "ref": item_ref, "direction": "down", "amount": 60 }
        }),
        &identity,
        future(),
        &never_cancelled,
    );
    assert_eq!(
        first_scroll,
        json!({}),
        "first scroll failed: {first_scroll}"
    );
    let y_after_first = *harness.scroll_y.lock().unwrap();
    assert!(
        y_after_first >= 59.0,
        "expected first scroll to advance y to ~60, got {y_after_first}"
    );

    let second_scroll = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-live-scroll",
            "document": "doc-live-scroll",
            "command": { "action": "scroll", "ref": item_ref, "direction": "down", "amount": 60 }
        }),
        &identity,
        future(),
        &never_cancelled,
    );
    assert_eq!(
        second_scroll,
        json!({}),
        "second scroll failed: {second_scroll}"
    );
    let y_after_second = *harness.scroll_y.lock().unwrap();
    assert!(
        y_after_second >= y_after_first + 59.0,
        "expected second scroll on same ref to read live offset and advance past {y_after_first}, got {y_after_second}"
    );

    // Disable the input in the live UI without re-inspecting; `type` must read current frame state
    // (refreshing on demand after an uncaptured redraw) and refuse because the field is disabled.
    INPUT_DISABLED.store(true, Ordering::Release);
    bridge.mark_frame_stale();
    let typed = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-live-scroll",
            "document": "doc-live-scroll",
            "command": { "action": "type", "ref": input_ref, "text": "blocked", "clear": false }
        }),
        &identity,
        future(),
        &never_cancelled,
    );
    assert!(
        typed["error"]
            .as_str()
            .is_some_and(|msg| msg.contains("disabled")),
        "expected live disabled refusal, got {typed}"
    );
}

#[test]
fn concurrent_type_actions_serialize_across_two_live_text_inputs() {
    struct DualUiState {
        first: TextEdit,
        second: TextEdit,
    }

    fn dual_view(s: &DualUiState, _: &mut rune::Cx<DualUiState>) -> rune::El {
        col()
            .full_width()
            .full_height()
            .child(
                layout::input(&s.first)
                    .key("field-alpha")
                    .label("Alpha input")
                    .on_edit(|st: &mut DualUiState| &mut st.first),
            )
            .child(
                layout::input(&s.second)
                    .key("field-beta")
                    .label("Beta input")
                    .on_edit(|st: &mut DualUiState| &mut st.second),
            )
    }

    struct LiveDualInputHarness {
        tx: Mutex<Option<mpsc::Sender<UiTask>>>,
        worker: Mutex<Option<thread::JoinHandle<()>>>,
    }

    impl LiveDualInputHarness {
        fn spawn(bridge: Arc<AutomationBridge>) -> Self {
            let (tx, rx) = mpsc::channel::<UiTask>();
            let worker = thread::spawn(move || {
                let mut dummy_state = crate::init();
                let mut rt = Runtime::new(
                    DualUiState {
                        first: TextEdit::new(""),
                        second: TextEdit::new(""),
                    },
                    dual_view,
                    (360.0, 200.0),
                    Env::new(true, 1.0),
                );
                rt.frame(0.0);
                while let Ok(task) = rx.recv() {
                    let changed = rt.update_if(|_dual, ui_tx| task(&mut dummy_state, ui_tx));
                    if changed {
                        thread::sleep(Duration::from_millis(5));
                        rt.frame(0.0);
                        let focused_key = rt.presented_focus_key().map(str::to_owned);
                        bridge.publish_accessibility_frame(&rt.accessibility_json(), focused_key);
                    }
                }
            });
            Self {
                tx: Mutex::new(Some(tx)),
                worker: Mutex::new(Some(worker)),
            }
        }
    }

    impl Drop for LiveDualInputHarness {
        fn drop(&mut self) {
            self.tx.lock().unwrap().take();
            if let Some(worker) = self.worker.lock().unwrap().take() {
                let _ = worker.join();
            }
        }
    }

    impl WindowDispatcher for LiveDualInputHarness {
        fn dispatch(&self, f: UiTask) -> bool {
            self.tx
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|tx| tx.send(f).is_ok())
        }
    }

    let bridge = Arc::new(AutomationBridge::default());
    let identity = test_identity();
    let harness = Arc::new(LiveDualInputHarness::spawn(bridge.clone()));
    bridge.set_dispatcher(harness);
    bridge.mark_ready("win-dual-1".into(), "doc-dual-1".into());

    let inspected = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-dual-1",
            "command": { "action": "inspect" }
        }),
        &identity,
        future(),
        &never_cancelled,
    );
    let snap = inspected["snapshot"].as_str().expect("snapshot text");
    let alpha_ref = snap
        .lines()
        .find(|line| line.contains("Alpha input"))
        .and_then(extract_ref)
        .expect("Alpha input ref");
    let beta_ref = snap
        .lines()
        .find(|line| line.contains("Beta input"))
        .and_then(extract_ref)
        .expect("Beta input ref");

    let start = Arc::new(std::sync::Barrier::new(2));
    let t1 = {
        let bridge = bridge.clone();
        let identity = identity.clone();
        let start = start.clone();
        thread::spawn(move || {
            start.wait();
            bridge.handle_request(
                "developer.execute",
                &json!({
                    "runId": "run-test-1",
                    "windowId": "main",
                    "windowInstance": "win-dual-1",
                    "document": "doc-dual-1",
                    "command": {
                        "action": "type",
                        "ref": alpha_ref,
                        "text": "alpha-payload",
                        "clear": true
                    }
                }),
                &identity,
                future(),
                &never_cancelled,
            )
        })
    };
    let t2 = {
        let bridge = bridge.clone();
        let identity = identity.clone();
        let start = start.clone();
        thread::spawn(move || {
            start.wait();
            bridge.handle_request(
                "developer.execute",
                &json!({
                    "runId": "run-test-1",
                    "windowId": "main",
                    "windowInstance": "win-dual-1",
                    "document": "doc-dual-1",
                    "command": {
                        "action": "type",
                        "ref": beta_ref,
                        "text": "beta-payload",
                        "clear": true
                    }
                }),
                &identity,
                future(),
                &never_cancelled,
            )
        })
    };

    let res1 = t1.join().unwrap();
    let res2 = t2.join().unwrap();
    assert_eq!(
        res1,
        json!({ "value": "alpha-payload" }),
        "first type: {res1}"
    );
    assert_eq!(
        res2,
        json!({ "value": "beta-payload" }),
        "second type: {res2}"
    );

    let after = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-dual-1",
            "command": { "action": "inspect" }
        }),
        &identity,
        future(),
        &never_cancelled,
    );
    let after_snap = after["snapshot"].as_str().expect("final snapshot");
    assert!(
        after_snap
            .lines()
            .any(|line| line.contains("Alpha input") && line.contains("alpha-payload")),
        "Alpha input lost its value: {after_snap}"
    );
    assert!(
        after_snap
            .lines()
            .any(|line| line.contains("Beta input") && line.contains("beta-payload")),
        "Beta input lost its value: {after_snap}"
    );

    // While a `wait` holds the per-window operation gate, `developer.status` stays non-blocking
    // and a queued `developer.execute` honors its own expiry deadline.
    let holder = {
        let bridge = bridge.clone();
        let identity = identity.clone();
        thread::spawn(move || {
            bridge.handle_request(
                "developer.execute",
                &json!({
                    "runId": "run-test-1",
                    "windowId": "main",
                    "windowInstance": "win-dual-1",
                    "document": "doc-dual-1",
                    "command": { "action": "wait", "text": "NeverAppears", "gone": false, "timeout": 250 }
                }),
                &identity,
                future(),
                &never_cancelled,
            )
        })
    };
    thread::sleep(Duration::from_millis(30));

    let status = bridge.handle_request(
        "developer.status",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-dual-1"
        }),
        &identity,
        future(),
        &never_cancelled,
    );
    assert_eq!(status["status"]["state"], "ready");

    let expired = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-dual-1",
            "command": { "action": "context" }
        }),
        &identity,
        Instant::now() + Duration::from_millis(60),
        &never_cancelled,
    );
    assert_eq!(expired["error"], "Native request expired before execution");

    let waited = holder.join().unwrap();
    assert_eq!(
        waited["error"],
        "\"NeverAppears\" did not appear within 250 ms"
    );
}
