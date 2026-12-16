//! End-to-end behavioral tests for the live Rune automation driver (`click`, right-click,
//! occlusion refusal, `hover`, `drag`, wheel `scroll`, `select` on `rune_kit::Select` and
//! `PopupMenu`, unkeyed `type` click-to-focus, PNG screenshot conversion/encoding, diagnostics,
//! and `developer.restartScope` / `developer.reconnect`) — strictly headless (no visible window).
use super::{
    AutomationBridge, HostIdentity, UiTask, WindowDispatcher,
    restart::{
        DeveloperRestart, RECONNECT_RECEIPT_TTL, RELAUNCH_MARKER, RelaunchPlan, RelaunchScheduler,
        parse_startup_handoff,
    },
};
#[cfg(feature = "test-support")]
use super::{
    LiveDriver, PointerAction, snapshot::RefTarget, to_live_pointer, to_live_target,
    wait_live_reply,
};
#[cfg(feature = "test-support")]
use rune::{Cx, El, Env, Runtime};
use rune_theme_codenomad::automation::{encode_png_bytes, pixels_to_rgba8};
#[cfg(feature = "test-support")]
use rune_theme_codenomad::{
    automation::{LiveCommand, LiveJob, LiveOutcome, advance_live_job},
    automation_scene::{FullWidgetState, full_widget_view},
};
use serde_json::json;
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
#[cfg(feature = "test-support")]
use std::{sync::mpsc, thread};

fn test_identity() -> HostIdentity {
    HostIdentity {
        native_identity: "rune:0123456789abcdef".into(),
        run_id: "run-live-1".into(),
    }
}

fn future() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

fn never_cancelled() -> bool {
    false
}

#[cfg(feature = "test-support")]
fn extract_ref(line: &str) -> Option<String> {
    let start = line.find("[e")? + 1;
    let end = line[start..].find(']')? + start;
    Some(line[start..end].to_owned())
}

#[cfg(feature = "test-support")]
fn find_ref(snapshot: &str, needle: &str) -> String {
    snapshot
        .lines()
        .find(|line| line.contains(needle))
        .and_then(extract_ref)
        .unwrap_or_else(|| panic!("expected ref containing {needle:?} in snapshot:\n{snapshot}"))
}

#[cfg(feature = "test-support")]
enum HarnessMsg<S> {
    Ui(UiTask),
    Live(LiveJob),
    InspectState(Box<dyn FnOnce(&S) + Send>),
    Screenshot(mpsc::SyncSender<Result<Vec<u8>, String>>),
}

/// Exercises desktop actions with the Rune runtime and headless popup handling.
#[cfg(feature = "test-support")]
struct HeadlessLiveHarness<S: Send + 'static> {
    tx: Mutex<Option<mpsc::Sender<HarnessMsg<S>>>>,
    worker: Mutex<Option<thread::JoinHandle<()>>>,
}

#[cfg(feature = "test-support")]
impl<S: Send + 'static> HeadlessLiveHarness<S> {
    fn spawn(
        bridge: Arc<AutomationBridge>,
        init: S,
        view: fn(&S, &mut Cx<S>) -> El,
        viewport: (f32, f32),
    ) -> Arc<Self> {
        let (tx, rx) = mpsc::channel::<HarnessMsg<S>>();
        let worker_bridge = bridge.clone();
        let worker = thread::spawn(move || {
            let mut dummy_state = crate::init();
            let mut rt = Runtime::new(init, view, viewport, Env::new(true, 1.0));
            rt.frame(0.0);
            let publish = |rt: &Runtime<S>| {
                let focused = rt.presented_focus_key().map(str::to_owned);
                worker_bridge.publish_accessibility_frame(&rt.accessibility_json(), focused);
            };
            publish(&rt);

            while let Ok(msg) = rx.recv() {
                match msg {
                    HarnessMsg::Ui(task) => {
                        let changed = rt.update_if(|_s, ui_tx| task(&mut dummy_state, ui_tx));
                        if changed {
                            rt.frame(1.0 / 60.0);
                            publish(&rt);
                        }
                    }
                    HarnessMsg::Live(mut job) => loop {
                        match advance_live_job(&mut rt, &mut job) {
                            Ok(None) => {
                                rt.frame(1.0 / 60.0);
                                publish(&rt);
                            }
                            Ok(Some(outcome)) => {
                                // Publish the resulting UI before waking the caller.
                                publish(&rt);
                                job.finish(Ok(outcome));
                                break;
                            }
                            Err(err) => {
                                job.finish(Err(err));
                                break;
                            }
                        }
                    },
                    HarnessMsg::InspectState(read) => {
                        read(&rt.state);
                    }
                    HarnessMsg::Screenshot(reply) => {
                        let (w, h) = (viewport.0 as u32, viewport.1 as u32);
                        let mut rgba = vec![0u8; (w * h * 4) as usize];
                        for px in rgba.chunks_exact_mut(4) {
                            px.copy_from_slice(&[0x18, 0x20, 0x2c, 0xff]);
                        }
                        let _ = reply.try_send(encode_png_bytes(w, h, &rgba));
                    }
                }
            }
        });
        Arc::new(Self {
            tx: Mutex::new(Some(tx)),
            worker: Mutex::new(Some(worker)),
        })
    }

    fn read_state<R: Send + 'static>(&self, f: impl FnOnce(&S) -> R + Send + 'static) -> R {
        let (tx, rx) = mpsc::sync_channel(1);
        self.tx
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .send(HarnessMsg::InspectState(Box::new(move |s| {
                let _ = tx.send(f(s));
            })))
            .unwrap();
        rx.recv_timeout(Duration::from_secs(2)).unwrap()
    }
}

#[cfg(feature = "test-support")]
impl<S: Send + 'static> Drop for HeadlessLiveHarness<S> {
    fn drop(&mut self) {
        self.tx.lock().unwrap().take();
        if let Some(worker) = self.worker.lock().unwrap().take() {
            let _ = worker.join();
        }
    }
}

#[cfg(feature = "test-support")]
impl<S: Send + 'static> WindowDispatcher for HeadlessLiveHarness<S> {
    fn dispatch(&self, f: UiTask) -> bool {
        self.tx
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|tx| tx.send(HarnessMsg::Ui(f)).is_ok())
    }
}

#[cfg(feature = "test-support")]
impl<S: Send + 'static> LiveDriver for HeadlessLiveHarness<S> {
    fn inject_pointer(
        &self,
        action: &PointerAction,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<(), String> {
        let (tx, rx) = mpsc::sync_channel(1);
        let live_action = to_live_pointer(action)?;
        let job = LiveJob::new(LiveCommand::Pointer(live_action), tx);
        self.tx
            .lock()
            .unwrap()
            .as_ref()
            .ok_or_else(|| "Harness stopped".to_owned())?
            .send(HarnessMsg::Live(job))
            .map_err(|_| "Harness stopped".to_owned())?;
        let _ = wait_live_reply(&rx, expires, cancelled, "Timed out")?;
        Ok(())
    }

    fn inject_wheel(
        &self,
        target: Option<&RefTarget>,
        fallback_point: Option<[f32; 2]>,
        dx: f32,
        dy: f32,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<bool, String> {
        let (tx, rx) = mpsc::sync_channel(1);
        let job = LiveJob::new(
            LiveCommand::Wheel {
                target: target.map(to_live_target),
                fallback_point,
                dx,
                dy,
            },
            tx,
        );
        self.tx
            .lock()
            .unwrap()
            .as_ref()
            .ok_or_else(|| "Harness stopped".to_owned())?
            .send(HarnessMsg::Live(job))
            .map_err(|_| "Harness stopped".to_owned())?;
        let _ = wait_live_reply(&rx, expires, cancelled, "Timed out")?;
        Ok(true)
    }

    fn resolve_popup(
        &self,
        wanted: &[String],
        dismiss_on_miss: bool,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Option<Vec<String>>, String> {
        let (tx, rx) = mpsc::sync_channel(1);
        let job = LiveJob::new(
            LiveCommand::ResolvePopup {
                wanted: wanted.to_vec(),
                dismiss_on_miss,
            },
            tx,
        );
        self.tx
            .lock()
            .unwrap()
            .as_ref()
            .ok_or_else(|| "Harness stopped".to_owned())?
            .send(HarnessMsg::Live(job))
            .map_err(|_| "Harness stopped".to_owned())?;
        match wait_live_reply(&rx, expires, cancelled, "Timed out")? {
            LiveOutcome::PopupResolved(selected) => Ok(selected),
            LiveOutcome::Done => Ok(None),
        }
    }

    fn capture_png(
        &self,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Vec<u8>, String> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.tx
            .lock()
            .unwrap()
            .as_ref()
            .ok_or_else(|| "Harness stopped".to_owned())?
            .send(HarnessMsg::Screenshot(tx))
            .map_err(|_| "Harness stopped".to_owned())?;
        wait_live_reply(&rx, expires, cancelled, "Timed out")
    }
}

#[cfg(feature = "test-support")]
fn exec(bridge: &AutomationBridge, command: serde_json::Value) -> serde_json::Value {
    bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-live-1",
            "windowId": "main",
            "windowInstance": "win-live-1",
            "document": "doc-live-1",
            "command": command,
        }),
        &test_identity(),
        future(),
        &never_cancelled,
    )
}

#[cfg(feature = "test-support")]
#[test]
fn live_driver_executes_click_right_click_hover_drag_wheel_select_unkeyed_type_and_screenshot() {
    let bridge = Arc::new(AutomationBridge::default());
    let harness = HeadlessLiveHarness::spawn(
        bridge.clone(),
        FullWidgetState {
            selected_plan: "Free".into(),
            ..Default::default()
        },
        full_widget_view,
        (640.0, 420.0),
    );
    bridge.set_dispatcher(harness.clone());
    bridge.set_live_driver(harness.clone());
    bridge.mark_ready("win-live-1".into(), "doc-live-1".into());

    let inspected = exec(&bridge, json!({ "action": "inspect" }));
    let snap = inspected["snapshot"].as_str().expect("snapshot");

    let primary_ref = find_ref(snap, "Primary action");
    let unkeyed_ref = find_ref(snap, "Unkeyed action");
    let disabled_ref = find_ref(snap, "Disabled action");
    let drag_src_ref = find_ref(snap, "Drag source");
    let drag_dst_ref = find_ref(snap, "Drag target");
    let wheel_ref = find_ref(snap, "Wheel pad");
    let scroller_ref = find_ref(snap, "Unkeyed scroller");
    let plan_ref = find_ref(snap, "Billing plan");
    let popup_ref = find_ref(snap, "Popup mode");
    let unkeyed_input_ref = find_ref(snap, "Unkeyed note");

    // 1. Left click on keyed button (passes right through transparent passive overlay wrapper!).
    assert_eq!(
        exec(&bridge, json!({ "action": "click", "ref": primary_ref })),
        json!({})
    );
    assert_eq!(harness.read_state(|s| s.left_clicks), 1);

    // 2. Left click on unkeyed button (resolved via live bounds!).
    assert_eq!(
        exec(&bridge, json!({ "action": "click", "ref": unkeyed_ref })),
        json!({})
    );
    assert_eq!(harness.read_state(|s| s.unkeyed_clicks), 1);

    // 3. Right click triggers `on_secondary_press`.
    assert_eq!(
        exec(
            &bridge,
            json!({ "action": "click", "ref": primary_ref, "button": "right" })
        ),
        json!({})
    );
    assert_eq!(harness.read_state(|s| s.right_clicks), 1);

    // 4. Disabled target refuses click cleanly.
    let disabled_err = exec(&bridge, json!({ "action": "click", "ref": disabled_ref }));
    assert!(
        disabled_err["error"]
            .as_str()
            .is_some_and(|e| e.contains("disabled")),
        "expected disabled error, got {disabled_err}"
    );

    // 5. Hover activates `on_hover_change`.
    assert_eq!(
        exec(&bridge, json!({ "action": "hover", "ref": primary_ref })),
        json!({})
    );
    assert!(harness.read_state(|s| s.hovered_target));

    // 6. Drag executes Down -> stepped Moves -> Up with real horizontal travel.
    assert_eq!(
        exec(
            &bridge,
            json!({ "action": "drag", "ref": drag_src_ref, "to": drag_dst_ref })
        ),
        json!({})
    );
    let (phases, dx) = harness.read_state(|s| (s.drag_phases.clone(), s.drag_total_dx));
    assert_eq!(phases.first().copied(), Some("down"));
    assert!(
        phases.contains(&"move"),
        "expected intermediate drag move phases: {phases:?}"
    );
    assert_eq!(phases.last().copied(), Some("up"));
    assert!(
        dx > 50.0,
        "expected real horizontal drag travel > 50pt, got {dx}"
    );

    // 7. Wheel scroll reaches custom `on_wheel` handler with exact sign convention.
    assert_eq!(
        exec(
            &bridge,
            json!({ "action": "scroll", "ref": wheel_ref, "direction": "down", "amount": 120 })
        ),
        json!({})
    );
    assert_eq!(
        exec(
            &bridge,
            json!({ "action": "scroll", "ref": wheel_ref, "direction": "right", "amount": 45 })
        ),
        json!({})
    );
    let deltas = harness.read_state(|s| s.wheel_deltas.clone());
    assert_eq!(deltas, vec![(0.0, -120.0), (-45.0, 0.0)]);

    // 8. Wheel scroll scrolls an unkeyed `ScrollSpec` container.
    assert_eq!(
        exec(
            &bridge,
            json!({ "action": "scroll", "ref": scroller_ref, "direction": "down", "amount": 80 })
        ),
        json!({})
    );
    {
        let _demand = bridge.hold_inspect_demand();
        let after_scroll = bridge
            .ensure_fresh_tree(future(), &never_cancelled)
            .unwrap();
        let scroller_target = bridge
            .current_ref_target(&scroller_ref)
            .expect("unkeyed scroller ref remains resolvable after wheel scroll");
        let scroll_y = scroller_target.scroll.expect("scroll offsets")[1];
        assert!(
            scroll_y > 0.0 && after_scroll.contains_text("Line 0"),
            "expected unkeyed scroller offset > 0, got {scroll_y}"
        );
    }

    // 9. Select on real `rune_kit::Select`: opens listbox, picks "Enterprise", closes listbox.
    let selected = exec(
        &bridge,
        json!({ "action": "select", "ref": plan_ref, "values": ["Enterprise"] }),
    );
    assert_eq!(selected, json!({ "selected": ["Enterprise"] }));
    assert_eq!(
        harness.read_state(|s| (s.selected_plan.clone(), s.select_open)),
        ("Enterprise".into(), false)
    );

    // 10. Select with missing option fails cleanly AND dismisses the opened listbox.
    let missing = exec(
        &bridge,
        json!({ "action": "select", "ref": plan_ref, "values": ["Nonexistent"] }),
    );
    assert!(
        missing["error"].as_str().is_some_and(|e| {
            e.contains("No option matching")
                && e.contains("Available options:")
                && e.contains("Enterprise")
        }),
        "expected missing option error, got {missing}"
    );
    assert!(
        !harness.read_state(|s| s.select_open),
        "missing option must close opened listbox"
    );

    // 11. Select on combobox opening a `rune::PopupMenu` resolves the item cleanly.
    let popup_res = exec(
        &bridge,
        json!({ "action": "select", "ref": popup_ref, "values": ["Safe"] }),
    );
    assert_eq!(popup_res, json!({ "selected": ["Safe"] }));
    assert_eq!(
        harness.read_state(|s| s.popup_choice.clone()),
        Some("safe".into())
    );

    // 12. Disabled popup menu item is refused cleanly.
    let popup_disabled = exec(
        &bridge,
        json!({ "action": "select", "ref": popup_ref, "values": ["Locked"] }),
    );
    assert!(
        popup_disabled["error"]
            .as_str()
            .is_some_and(|e| e.contains("disabled")),
        "expected disabled popup item refusal, got {popup_disabled}"
    );

    // 13. `type` on an unkeyed editable TextEdit succeeds via live click-to-focus fallback!
    let typed = exec(
        &bridge,
        json!({ "action": "type", "ref": unkeyed_input_ref, "text": "Hello Rune!", "clear": true }),
    );
    assert_eq!(typed, json!({ "value": "Hello Rune!" }));
    assert_eq!(
        harness.read_state(|s| s.unkeyed_input.text.clone()),
        "Hello Rune!"
    );

    // 14. Screenshot returns valid base64 PNG.
    let shot = exec(&bridge, json!({ "action": "screenshot" }));
    assert_eq!(shot["image"]["mime"], "image/png");
    use base64::Engine as _;
    let png = base64::engine::general_purpose::STANDARD
        .decode(shot["image"]["data"].as_str().expect("base64"))
        .expect("valid base64");
    assert!(
        png.starts_with(b"\x89PNG\r\n\x1a\n"),
        "expected PNG magic header"
    );
}

#[cfg(feature = "test-support")]
#[test]
fn a_keyed_ref_cannot_activate_a_replacement_with_another_role() {
    #[derive(Default)]
    struct State {
        replaced: bool,
        clicks: Vec<&'static str>,
    }

    fn view(state: &State, _: &mut Cx<State>) -> El {
        use rune_theme_codenomad::button::Button;

        let control = |key: &'static str, name: &'static str| {
            Button::link(name)
                .navigation_link(state.replaced)
                .key(key)
                .on_press(move |s: &mut State| s.clicks.push(name))
                .build()
        };
        rune::col()
            .child(
                Button::secondary("Replace")
                    .key("replace")
                    .on_press(|s: &mut State| s.replaced = true)
                    .build(),
            )
            .child(control("B", "Target"))
            .child(
                rune::row()
                    .key("status-section-header-Usage")
                    .child(control("trigger", "Usage")),
            )
    }

    let bridge = Arc::new(AutomationBridge::default());
    let harness =
        HeadlessLiveHarness::spawn(bridge.clone(), State::default(), view, (400.0, 240.0));
    bridge.set_dispatcher(harness.clone());
    bridge.set_live_driver(harness.clone());
    bridge.mark_ready("win-live-1".into(), "doc-live-1".into());
    let inspect = || exec(&bridge, json!({"action": "inspect"}));
    let click = |id: &str| exec(&bridge, json!({"action": "click", "ref": id}));
    let initial = inspect();
    let snapshot = initial["snapshot"].as_str().unwrap();
    let names = ["Target", "Usage"];
    let old = names.map(|name| find_ref(snapshot, &format!("button \"{name}\"")));
    assert_eq!(click(&find_ref(snapshot, "Replace")), json!({}));
    let reject_old = || {
        for id in &old {
            let result = click(id);
            assert!(
                result["error"]
                    .as_str()
                    .is_some_and(|s| s.contains("no longer in the page")),
                "stale click on {id}: {result}"
            );
        }
        assert!(harness.read_state(|s| s.clicks.is_empty()));
    };
    reject_old();
    let current = inspect();
    reject_old();
    for name in names {
        let id = find_ref(
            current["snapshot"].as_str().unwrap(),
            &format!("link \"{name}\""),
        );
        assert_eq!(click(&id), json!({}));
    }
    assert_eq!(harness.read_state(|s| s.clicks.clone()), names);
}

#[cfg(feature = "test-support")]
#[test]
fn live_driver_refuses_clicks_on_covered_elements_without_firing_handler() {
    // 1. Covered by an interactive scrim/dialog.
    let bridge = Arc::new(AutomationBridge::default());
    let harness = HeadlessLiveHarness::spawn(
        bridge.clone(),
        FullWidgetState {
            cover_interactive: true,
            ..Default::default()
        },
        full_widget_view,
        (640.0, 420.0),
    );
    bridge.set_dispatcher(harness.clone());
    bridge.set_live_driver(harness.clone());
    bridge.mark_ready("win-live-1".into(), "doc-live-1".into());

    let snap = exec(&bridge, json!({ "action": "inspect" }))["snapshot"]
        .as_str()
        .unwrap()
        .to_owned();
    let primary_ref = find_ref(&snap, "Primary action");
    let refused = exec(&bridge, json!({ "action": "click", "ref": primary_ref }));
    assert!(
        refused["error"]
            .as_str()
            .is_some_and(|e| e.contains("covered by")),
        "expected covered refusal for interactive scrim, got {refused}"
    );
    assert_eq!(harness.read_state(|s| s.left_clicks), 0);

    // 2. Covered by an opaque non-interactive banner.
    let bridge2 = Arc::new(AutomationBridge::default());
    let harness2 = HeadlessLiveHarness::spawn(
        bridge2.clone(),
        FullWidgetState {
            cover_opaque: true,
            ..Default::default()
        },
        full_widget_view,
        (640.0, 420.0),
    );
    bridge2.set_dispatcher(harness2.clone());
    bridge2.set_live_driver(harness2.clone());
    bridge2.mark_ready("win-live-1".into(), "doc-live-1".into());

    let snap2 = exec(&bridge2, json!({ "action": "inspect" }))["snapshot"]
        .as_str()
        .unwrap()
        .to_owned();
    let primary_ref2 = find_ref(&snap2, "Primary action");
    let refused2 = exec(&bridge2, json!({ "action": "click", "ref": primary_ref2 }));
    assert!(
        refused2["error"]
            .as_str()
            .is_some_and(|e| e.contains("covered by")),
        "expected covered refusal for opaque cover, got {refused2}"
    );
    assert_eq!(harness2.read_state(|s| s.left_clicks), 0);
}

#[test]
fn screenshot_pixel_format_conversion_and_png_encoding_cover_all_surface_formats() {
    let rgba = pixels_to_rgba8(&[10, 20, 30, 255, 40, 50, 60, 128], 2, 1, "Rgba8Unorm").unwrap();
    assert_eq!(rgba, vec![10, 20, 30, 255, 40, 50, 60, 128]);

    let bgra = pixels_to_rgba8(&[30, 20, 10, 255], 1, 1, "Bgra8Unorm").unwrap();
    assert_eq!(bgra, vec![10, 20, 30, 255]);

    let mut f16_raw = Vec::new();
    for bits in [0x3c00u16, 0x0000, 0x3c00, 0x3c00] {
        f16_raw.extend_from_slice(&bits.to_le_bytes());
    }
    let hdr = pixels_to_rgba8(&f16_raw, 1, 1, "Rgba16Float").unwrap();
    assert_eq!(hdr, vec![255, 0, 255, 255]);

    let packed: u32 = 0x3ff | (0x3ff << 20) | (0x3 << 30);
    let ten_bit = pixels_to_rgba8(&packed.to_le_bytes(), 1, 1, "Rgb10a2Unorm").unwrap();
    assert_eq!(ten_bit, vec![255, 0, 255, 255]);

    let png = encode_png_bytes(2, 1, &rgba).unwrap();
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
}

#[test]
fn restart_scope_and_reconnect_enforce_exact_receipt_concurrency_and_ttl() {
    struct FakeScheduler {
        plans: Mutex<Vec<RelaunchPlan>>,
        quit_called: AtomicBool,
    }
    impl RelaunchScheduler for FakeScheduler {
        fn schedule(
            &self,
            plan: RelaunchPlan,
            _delay: Duration,
            quit: Arc<dyn Fn() + Send + Sync>,
        ) -> Result<(), String> {
            self.plans.lock().unwrap().push(plan);
            quit();
            self.quit_called.store(true, Ordering::SeqCst);
            Ok(())
        }
    }
    struct QuitSpyDispatcher {
        quitted: AtomicBool,
    }
    impl WindowDispatcher for QuitSpyDispatcher {
        fn dispatch(&self, _f: UiTask) -> bool {
            true
        }
        fn quit(&self) {
            self.quitted.store(true, Ordering::SeqCst);
        }
    }

    let bridge = Arc::new(AutomationBridge::default());
    let scheduler = Arc::new(FakeScheduler {
        plans: Mutex::new(Vec::new()),
        quit_called: AtomicBool::new(false),
    });
    let dispatcher = Arc::new(QuitSpyDispatcher {
        quitted: AtomicBool::new(false),
    });
    bridge.set_dispatcher(dispatcher.clone());
    bridge.set_relaunch_scheduler(scheduler.clone());
    bridge.set_relaunch_executable(Some(PathBuf::from("C:\\fake\\codenomad-rune.exe")));
    bridge.mark_ready("win-r-1".into(), "doc-r-1".into());

    let identity = test_identity();
    let restart_id = "12345678-1234-4123-8123-123456789abc";
    let receipt = json!({
        "runId": "run-live-1",
        "nativeIdentity": "rune:0123456789abcdef",
        "windowId": "main",
        "windowInstance": "win-r-1",
        "restartId": restart_id,
    });

    assert!(
        bridge
            .handle_protocol_request(
                "developer.restartScope",
                &json!({ "runId": "run-live-1", "nativeIdentity": "rune:0123456789abcdef", "windowId": "main", "restartId": "not-a-uuid" }),
                &identity,
                future(),
                &never_cancelled,
            )
            .is_err()
    );

    assert!(
        bridge
            .handle_protocol_request(
                "developer.restartScope",
                &json!({
                    "runId": "run-live-1",
                    "nativeIdentity": "rune:0123456789abcdef",
                    "windowId": "main",
                    "windowInstance": "win-other",
                    "restartId": restart_id,
                }),
                &identity,
                future(),
                &never_cancelled,
            )
            .is_err()
    );

    // Expired request must be refused before reserving restart.
    let expired_restart = bridge.handle_protocol_request(
        "developer.restartScope",
        &receipt,
        &identity,
        Instant::now().checked_sub(Duration::from_secs(1)).unwrap(),
        &never_cancelled,
    );
    assert!(
        expired_restart.unwrap_err().contains("expired"),
        "expired restartScope must be refused before reserving"
    );

    let ack = bridge
        .handle_protocol_request(
            "developer.restartScope",
            &receipt,
            &identity,
            future(),
            &never_cancelled,
        )
        .expect("restart ack");
    assert_eq!(ack, receipt);
    assert!(scheduler.quit_called.load(Ordering::SeqCst));
    assert!(dispatcher.quitted.load(Ordering::SeqCst));
    assert_eq!(scheduler.plans.lock().unwrap().len(), 1);

    let duplicate = bridge.handle_protocol_request(
        "developer.restartScope",
        &receipt,
        &identity,
        future(),
        &never_cancelled,
    );
    assert!(
        duplicate.unwrap_err().contains("already in progress"),
        "second concurrent restart must be refused"
    );

    let parsed_handoff =
        parse_startup_handoff(&[RELAUNCH_MARKER.to_owned()], Some(&receipt.to_string()))
            .expect("valid startup handoff");
    assert_eq!(
        parse_startup_handoff(&[], Some(&receipt.to_string())),
        None,
        "marker arg must be required"
    );

    let successor = Arc::new(AutomationBridge::default());
    let next_identity = HostIdentity {
        native_identity: identity.native_identity.clone(),
        run_id: "run-live-2".into(),
    };
    successor.set_previous_restart(parsed_handoff.clone(), Instant::now());
    successor.record_diagnostic("warning", "startup notice");

    let starting = successor
        .handle_protocol_request(
            "developer.reconnect",
            &receipt,
            &next_identity,
            future(),
            &never_cancelled,
        )
        .expect("starting reconnect");
    assert_eq!(starting["status"]["state"], "starting");
    assert_eq!(starting["status"]["runId"], "run-live-2");
    assert_eq!(starting["status"]["restartId"], restart_id);
    assert_eq!(starting["logs"][0]["text"], "startup notice");

    successor.mark_ready("win-r-2".into(), "doc-r-2".into());
    let ready = successor
        .handle_protocol_request(
            "developer.reconnect",
            &receipt,
            &next_identity,
            future(),
            &never_cancelled,
        )
        .expect("ready reconnect");
    assert_eq!(ready["status"]["state"], "ready");
    assert_eq!(ready["status"]["windowInstance"], "win-r-2");
    assert_eq!(ready["status"]["runId"], "run-live-2");

    let expired_at = Instant::now()
        .checked_sub(RECONNECT_RECEIPT_TTL + Duration::from_secs(1))
        .unwrap();
    successor.set_previous_restart(DeveloperRestart::parse(&receipt).unwrap(), expired_at);
    let expired = successor.handle_protocol_request(
        "developer.reconnect",
        &receipt,
        &next_identity,
        future(),
        &never_cancelled,
    );
    assert_eq!(expired.unwrap_err(), "No matching CodeNomad relaunch");
}
