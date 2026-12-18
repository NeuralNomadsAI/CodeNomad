use super::super::{AutomationBridge, UiTask, WindowDispatcher};
use super::{SyncStateDispatcher, future, never_cancelled, test_identity};
use rune::{Env, Runtime, col, text};
use rune_theme_codenomad::{TextRole, layout::Layout};
use serde_json::json;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

#[test]
fn stale_frame_is_refused_and_timeout_zero_checks_fresh_tree_once() {
    let bridge = Arc::new(AutomationBridge::default());
    let identity = test_identity();
    bridge.mark_ready("win-stale-1".into(), "doc-stale-1".into());
    bridge.publish_accessibility_json(&rune::rune_json::json!({
        "role": "window",
        "children": [{ "role": "label", "name": "Already visible" }]
    }));

    // timeout=0 checks the current non-stale tree once and succeeds immediately.
    let immediate = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-stale-1",
            "document": "doc-stale-1",
            "command": { "action": "wait", "text": "Already visible", "gone": false, "timeout": 0 }
        }),
        &identity,
        future(),
        &never_cancelled,
    );
    assert_eq!(immediate["found"], true);
    assert!(immediate["waitedMs"].as_u64().is_some());

    // If an uncaptured frame rendered with no demand and no redraw follows, inspect refuses stale UI
    // instead of returning the outdated tree.
    bridge.mark_frame_stale();
    let stale_inspect = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-stale-1",
            "command": { "action": "inspect" }
        }),
        &identity,
        future(),
        &never_cancelled,
    );
    assert!(
        stale_inspect["error"]
            .as_str()
            .is_some_and(|msg| msg.contains("stale")),
        "expected stale refusal, got {stale_inspect}"
    );
}

#[test]
fn idle_on_frame_drawn_skips_capture_and_wakes_on_demand_after_mark_ready() {
    let bridge = Arc::new(AutomationBridge::default());
    let identity = test_identity();
    let mut rt = Runtime::new(
        crate::init(),
        |_: &crate::State, _| {
            col()
                .full_width()
                .full_height()
                .child(text("Ready text").text_role(TextRole::Body))
        },
        (320.0, 120.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // Without active automation demand, on_frame_drawn must skip accessibility serialization.
    bridge.on_frame_drawn(&rt);
    bridge.on_frame_drawn(&rt);
    assert_eq!(bridge.frame_generation(), 0);

    // After mark_ready on an idle window, an inspect wakes the window on demand and captures.
    bridge.set_dispatcher(Arc::new(SyncStateDispatcher::with_static_frame(
        bridge.clone(),
        rt.accessibility_json(),
        None,
    )));
    bridge.mark_ready("win-idle-1".into(), "doc-idle-1".into());

    let inspected = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-idle-1",
            "command": { "action": "inspect" }
        }),
        &identity,
        future(),
        &never_cancelled,
    );
    assert!(
        inspected["snapshot"]
            .as_str()
            .is_some_and(|snap| snap.contains("Ready text")),
        "idle inspect after mark_ready must capture on demand: {inspected}"
    );
    let after_inspect_gen = bridge.frame_generation();
    assert!(after_inspect_gen >= 1);

    // Once inspect finishes, DemandGuard drops and subsequent idle frames skip capture again.
    bridge.on_frame_drawn(&rt);
    assert_eq!(bridge.frame_generation(), after_inspect_gen);
}

#[test]
fn covered_window_refuses_stale_after_demand_drops_and_abandoned_dispatch_never_runs_late() {
    let bridge = Arc::new(AutomationBridge::default());
    let identity = test_identity();
    bridge.mark_ready("win-skip-1".into(), "doc-skip-1".into());
    bridge.publish_accessibility_json(&rune::rune_json::json!({
        "role": "window",
        "children": [{ "role": "label", "name": "Visible before occlusion" }]
    }));

    // First inspect succeeds while the freshly published tree is valid, then its DemandGuard
    // drops and marks the cached tree stale so a covered/minimised window that stops drawing
    // can never serve outdated UI on the next request.
    let ok_inspect = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-skip-1",
            "command": { "action": "inspect" }
        }),
        &identity,
        future(),
        &never_cancelled,
    );
    assert!(
        ok_inspect["snapshot"]
            .as_str()
            .is_some_and(|s| s.contains("Visible before occlusion")),
        "first inspect must succeed: {ok_inspect}"
    );

    let stale_inspect = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-skip-1",
            "command": { "action": "inspect" }
        }),
        &identity,
        future(),
        &never_cancelled,
    );
    assert!(
        stale_inspect["error"]
            .as_str()
            .is_some_and(|msg| msg.contains("stale")),
        "covered/non-drawing window after DemandGuard drop must refuse stale: {stale_inspect}"
    );

    // Queueing a UI task that times out before the UI thread drains it must mark the task
    // abandoned so draining the queue later never executes its side effect.
    struct QueuedDispatcher {
        tasks: Mutex<Vec<UiTask>>,
    }
    impl WindowDispatcher for QueuedDispatcher {
        fn dispatch(&self, f: UiTask) -> bool {
            self.tasks.lock().unwrap().push(f);
            true
        }
    }
    let queued = Arc::new(QueuedDispatcher {
        tasks: Mutex::new(Vec::new()),
    });
    bridge.set_dispatcher(queued.clone());

    let executed = Arc::new(AtomicBool::new(false));
    let executed_in_task = executed.clone();
    let result = bridge.dispatch_tx(
        move |_tx| {
            executed_in_task.store(true, Ordering::SeqCst);
            true
        },
        Instant::now() + Duration::from_millis(30),
        &never_cancelled,
    );
    assert!(result.is_err(), "expected timeout while UI queue is paused");

    // Drain the queued task on a worker thread after timeout: it must see TASK_ABANDONED and no-op.
    let tasks = std::mem::take(&mut *queued.tasks.lock().unwrap());
    assert_eq!(tasks.len(), 1);
    let drain = thread::spawn(move || {
        let mut state = crate::init();
        let mut ui_tx = rune::Tx::default();
        for task in tasks {
            let changed = task(&mut state, &mut ui_tx);
            assert!(!changed, "abandoned UI task must return false");
        }
    });
    drain.join().unwrap();
    assert!(
        !executed.load(Ordering::SeqCst),
        "abandoned dispatch_tx closure must never run after reporting timeout"
    );
}

#[test]
fn closing_a_window_revokes_an_already_queued_ui_action() {
    struct PausedDispatcher(mpsc::Sender<UiTask>);
    impl WindowDispatcher for PausedDispatcher {
        fn dispatch(&self, task: UiTask) -> bool {
            self.0.send(task).is_ok()
        }
    }

    let bridge = Arc::new(AutomationBridge::default());
    let (tx, rx) = mpsc::channel();
    bridge.set_dispatcher(Arc::new(PausedDispatcher(tx)));
    bridge.mark_ready("window".into(), "document".into());
    let worker = {
        let bridge = bridge.clone();
        thread::spawn(move || {
            bridge.dispatch_tx(
                |_| panic!("a closed window must not apply the queued action"),
                future(),
                &never_cancelled,
            )
        })
    };
    let task = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    bridge.mark_closed();
    assert!(!task(&mut (), &mut rune::Tx::default()));
    assert_eq!(worker.join().unwrap().unwrap_err()["stage"], "target");
    let result = bridge.dispatch_tx(
        |_| panic!("a closed window must not enqueue new actions"),
        future(),
        &never_cancelled,
    );
    assert_eq!(result.unwrap_err()["stage"], "target");
    assert!(rx.try_recv().is_err());
}

#[test]
fn covered_window_inspect_retries_transparently_until_covered_draw_publishes() {
    struct DelayedCoveredDispatcher {
        bridge: Arc<AutomationBridge>,
        dispatches: AtomicUsize,
        publish_on_dispatch: usize,
    }

    impl WindowDispatcher for DelayedCoveredDispatcher {
        fn dispatch(&self, f: UiTask) -> bool {
            let count = self.dispatches.fetch_add(1, Ordering::SeqCst) + 1;
            let mut state = crate::init();
            let mut tx = rune::Tx::default();
            let _ = f(&mut state, &mut tx);
            if count >= self.publish_on_dispatch {
                self.bridge
                    .publish_accessibility_json(&rune::rune_json::json!({
                        "role": "window",
                        "children": [{ "role": "label", "name": "Recovered while covered" }]
                    }));
            }
            true
        }
    }

    let bridge = Arc::new(AutomationBridge::default());
    let identity = test_identity();
    bridge.mark_ready("win-cov-1".into(), "doc-cov-1".into());
    bridge.publish_accessibility_json(&rune::rune_json::json!({
        "role": "window",
        "children": [{ "role": "label", "name": "Initial frame" }]
    }));
    bridge.mark_frame_stale();

    let dispatcher = Arc::new(DelayedCoveredDispatcher {
        bridge: bridge.clone(),
        dispatches: AtomicUsize::new(0),
        publish_on_dispatch: 2,
    });
    bridge.set_dispatcher(dispatcher.clone());

    let inspected = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-cov-1",
            "command": { "action": "inspect" }
        }),
        &identity,
        future(),
        &never_cancelled,
    );
    assert!(
        inspected["snapshot"]
            .as_str()
            .is_some_and(|s| s.contains("Recovered while covered")),
        "first inspect on a covered window must retry transparently and succeed once the covered draw lands: {inspected}"
    );
    assert!(
        dispatcher.dispatches.load(Ordering::SeqCst) >= 2,
        "inspect must request a retry frame after the first covered draw misses"
    );
}

#[test]
fn sh46_live_screenshot_skips_inspect_demand_and_avoids_a11y_serialization() {
    let bridge = Arc::new(AutomationBridge::default());
    bridge.install_compositor_driver();
    bridge.mark_ready("win-shot-1".into(), "doc-shot-1".into());
    let identity = test_identity();

    let saw_zero_demand = Arc::new(AtomicBool::new(false));
    let saw_live_work = Arc::new(AtomicBool::new(false));
    let frames_drawn = Arc::new(AtomicUsize::new(0));
    let saw_zero_worker = saw_zero_demand.clone();
    let saw_live_worker = saw_live_work.clone();
    let frames_worker = frames_drawn.clone();
    let worker_bridge = bridge.clone();

    struct ScreenshotDispatcher {
        tx: Mutex<Option<mpsc::Sender<UiTask>>>,
        worker: Mutex<Option<thread::JoinHandle<()>>>,
    }
    impl Drop for ScreenshotDispatcher {
        fn drop(&mut self) {
            self.tx.lock().unwrap().take();
            if let Some(worker) = self.worker.lock().unwrap().take() {
                let _ = worker.join();
            }
        }
    }
    impl WindowDispatcher for ScreenshotDispatcher {
        fn dispatch(&self, f: UiTask) -> bool {
            self.tx
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|tx| tx.send(f).is_ok())
        }
    }

    let (tx, rx) = mpsc::channel::<UiTask>();
    let worker = thread::spawn(move || {
        let mut rt = Runtime::new(
            crate::init(),
            |_s: &crate::State, _| {
                let mut list = col().full_width().full_height();
                for i in 0..48 {
                    list = list.child(text(format!("Subsession {i}")).text_role(TextRole::Body));
                }
                list
            },
            (320.0, 480.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        while let Ok(task) = rx.recv() {
            let changed = rt.update_if(|s, tx| task(s, tx));
            if changed {
                if worker_bridge.inspect_demand.load(Ordering::Acquire) == 0 {
                    saw_zero_worker.store(true, Ordering::Release);
                }
                if worker_bridge.live_channel.has_live_work() {
                    saw_live_worker.store(true, Ordering::Release);
                }
                rt.frame(0.0);
                // Complete the headless frame hook, then release the waiting screenshot call
                // cleanly (GPU readback PNG completion itself is tested in `rune-theme-codenomad`).
                worker_bridge.on_frame_drawn(&rt);
                frames_worker.fetch_add(1, Ordering::Relaxed);
                worker_bridge.live_channel.abort_all("headless-complete");
            }
        }
    });
    let dispatcher = Arc::new(ScreenshotDispatcher {
        tx: Mutex::new(Some(tx)),
        worker: Mutex::new(Some(worker)),
    });
    bridge.set_dispatcher(dispatcher);
    let before_gen = bridge.frame_generation();
    let res = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-shot-1",
            "document": "doc-shot-1",
            "command": { "action": "screenshot" }
        }),
        &identity,
        future(),
        &never_cancelled,
    );
    assert_eq!(res["error"], "headless-complete");
    assert!(
        saw_live_work.load(Ordering::Acquire),
        "SH46 capture_live_screenshot must mark live_channel active before compositor frame"
    );
    assert!(
        saw_zero_demand.load(Ordering::Acquire),
        "SH46 capture_live_screenshot must not raise inspect_demand"
    );
    assert_eq!(
        bridge.frame_generation(),
        before_gen,
        "SH46 on_frame_drawn during screenshot must not serialize accessibility JSON when inspect_demand is 0"
    );
    assert_eq!(frames_drawn.load(Ordering::Relaxed), 1);
}
