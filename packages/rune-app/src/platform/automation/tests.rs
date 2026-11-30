use super::{
    AutomationBridge, HostIdentity, LiveDriver, PointerAction, UiTask, WindowDispatcher, keys,
    snapshot::{CapturedTree, RefStore, SnapshotOptions, render_snapshot},
};
use rune::{Env, Key, Mods, Runtime, TextEdit, col, text};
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

fn test_identity() -> HostIdentity {
    HostIdentity {
        native_identity: "rune:0123456789abcdef".into(),
        run_id: "run-test-1".into(),
    }
}

fn future() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

fn never_cancelled() -> bool {
    false
}

struct SyncStateDispatcher {
    tx: Mutex<Option<mpsc::Sender<UiTask>>>,
    worker: Mutex<Option<thread::JoinHandle<()>>>,
}

impl SyncStateDispatcher {
    fn spawn() -> Self {
        let (tx, rx) = mpsc::channel::<UiTask>();
        let worker = thread::spawn(move || {
            let mut state = crate::init();
            while let Ok(task) = rx.recv() {
                let mut ui_tx = rune::Tx::default();
                let _ = task(&mut state, &mut ui_tx);
            }
        });
        Self {
            tx: Mutex::new(Some(tx)),
            worker: Mutex::new(Some(worker)),
        }
    }

    /// Dispatcher mirroring Rune's live `update_if(true) -> Gate::Draw -> on_frame_drawn` loop
    /// by republishing `a11y` whenever a dispatched task returns `true`.
    fn with_static_frame(
        bridge: Arc<AutomationBridge>,
        a11y: serde_json::Value,
        focused_key: Option<String>,
    ) -> Self {
        let (tx, rx) = mpsc::channel::<UiTask>();
        let worker = thread::spawn(move || {
            let mut state = crate::init();
            while let Ok(task) = rx.recv() {
                let mut ui_tx = rune::Tx::default();
                if task(&mut state, &mut ui_tx) {
                    bridge.publish_accessibility_frame(&a11y, focused_key.clone());
                }
            }
        });
        Self {
            tx: Mutex::new(Some(tx)),
            worker: Mutex::new(Some(worker)),
        }
    }
}

impl Drop for SyncStateDispatcher {
    fn drop(&mut self) {
        self.tx.lock().unwrap().take();
        if let Some(worker) = self.worker.lock().unwrap().take() {
            let _ = worker.join();
        }
    }
}

impl WindowDispatcher for SyncStateDispatcher {
    fn dispatch(&self, f: UiTask) -> bool {
        self.tx
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|tx| tx.send(f).is_ok())
    }
}

/// Real `rune::Runtime<RealUiState>` harness proving `Tx::focus`, `Tx::send_key` (both `press`
/// and `type`), `Tx::scroll_to`, and `rt.accessibility_json()` work end-to-end.
struct RealUiState {
    input: TextEdit,
    presses: Vec<String>,
}

fn real_ui_view(s: &RealUiState, _: &mut rune::Cx<RealUiState>) -> rune::El {
    let mut list = col()
        .key("items-list")
        .full_width()
        .remaining()
        .scroll(rune::ScrollSpec::default());
    for i in 0..20 {
        list = list.child(
            text(format!("Row {i}"))
                .text_role(TextRole::Body)
                .pad(Space::Xs),
        );
    }
    col()
        .full_width()
        .full_height()
        .child(text("Automation Fixture").text_role(TextRole::Body))
        .child(
            layout::input(&s.input)
                .key("composer-field")
                .label("Message composer")
                .on_edit(|st: &mut RealUiState| &mut st.input),
        )
        .child(
            layout::button("Send message", false, |st: &mut RealUiState| {
                st.presses.push("enter".into());
            })
            .key("submit-btn"),
        )
        .child(list)
}

#[test]
fn chord_parser_maps_named_keys_modifiers_and_refuses_unknown() {
    let enter = keys::parse_chord("Enter").unwrap();
    assert_eq!(enter.key, Key::Enter);
    assert_eq!(enter.mods, Mods::default());

    let shift_tab = keys::parse_chord("Shift+Tab").unwrap();
    assert_eq!(shift_tab.key, Key::Tab);
    assert!(shift_tab.mods.shift);

    let mod_k = keys::parse_chord("Mod+K").unwrap();
    assert_eq!(mod_k.key, Key::Command('k'));
    assert!(mod_k.mods.cmd);

    let f5 = keys::parse_chord("F5").unwrap();
    assert_eq!(f5.key, Key::Function(5));

    let plus = keys::parse_chord("+").unwrap();
    assert_eq!(plus.key, Key::Text("+".into()));

    let space = keys::parse_chord("Space").unwrap();
    assert_eq!(space.key, Key::Text(" ".into()));

    let shift_a = keys::parse_chord("Shift+a").unwrap();
    assert_eq!(shift_a.key, Key::Text("A".into()));
    assert!(shift_a.mods.shift);

    // `type` with newlines sends literal Key::Text (never synthesizes Key::Enter).
    let multiline = keys::text_key_events("first\r\nsecond\nthird", true);
    assert_eq!(multiline.len(), 3);
    assert_eq!(multiline[2].key, Key::Text("first\nsecond\nthird".into()));
    assert!(!multiline.iter().any(|ev| ev.key == Key::Enter));

    assert!(keys::parse_chord("Bogus+K").is_err());
    assert!(keys::parse_chord("UnknownKeyName").is_err());
    assert!(keys::parse_chord("F13").is_err());
}

#[test]
fn snapshot_renders_outline_expands_ref_filters_query_and_collapses_budget() {
    let sample = json!({
        "role": "window",
        "name": "CodeNomad Rune",
        "children": [
            {
                "role": "navigation",
                "name": "Sessions",
                "key": "nav-sessions",
                "children": [
                    { "role": "button", "name": "New session", "key": "btn-new", "actions": ["click", "focus"] },
                    { "role": "button", "name": "Search sessions", "key": "btn-search", "actions": ["click", "focus"] }
                ]
            },
            {
                "role": "main",
                "key": "main-pane",
                "children": [
                    { "role": "heading", "name": "Conversation", "level": 2 },
                    { "role": "label", "name": "Hello Rune" },
                    { "role": "text-input", "name": "Prompt", "value": "draft text", "key": "composer", "states": ["focused"], "actions": ["focus", "set-value"] }
                ]
            }
        ]
    });
    let tree = CapturedTree::from_accessibility_json(&sample).unwrap();
    let mut refs = RefStore::default();

    let full = render_snapshot(
        &tree,
        &mut refs,
        SnapshotOptions {
            root_ref: None,
            query: None,
            budget: 32_000,
        },
    )
    .unwrap();
    assert_eq!(full.collapsed, 0);
    assert!(full.text.contains("navigation \"Sessions\""));
    assert!(full.text.contains("button \"New session\""));
    assert!(full.text.contains("heading \"Conversation\""));
    assert!(full.text.contains("level=2"));
    assert!(full.text.contains("text \"Hello Rune\""));
    assert!(
        full.text.contains("textbox \"Prompt\"")
            && full.text.contains("value=\"draft text\"")
            && full.text.contains("focused")
    );

    // Query filters by role or text while keeping ancestors.
    let filtered = render_snapshot(
        &tree,
        &mut refs,
        SnapshotOptions {
            root_ref: None,
            query: Some("Search sessions"),
            budget: 32_000,
        },
    )
    .unwrap();
    assert!(filtered.text.contains("navigation \"Sessions\""));
    assert!(filtered.text.contains("button \"Search sessions\""));
    assert!(!filtered.text.contains("button \"New session\""));
    assert!(!filtered.text.contains("Hello Rune"));

    // Expanding by ref shows only that subtree.
    let nav_ref = full
        .text
        .lines()
        .find(|line| line.contains("navigation \"Sessions\""))
        .and_then(extract_ref)
        .unwrap();
    let subtree = render_snapshot(
        &tree,
        &mut refs,
        SnapshotOptions {
            root_ref: Some(&nav_ref),
            query: None,
            budget: 32_000,
        },
    )
    .unwrap();
    assert!(subtree.text.contains("button \"New session\""));
    assert!(!subtree.text.contains("Conversation"));

    // Tight budget collapses subtrees cleanly with `(+N hidden)` or `(+N more)`.
    let tight = render_snapshot(
        &tree,
        &mut refs,
        SnapshotOptions {
            root_ref: None,
            query: None,
            budget: 200,
        },
    )
    .unwrap();
    assert!(tight.collapsed > 0);
    assert!(tight.text.contains("hidden)") || tight.text.contains("more)"));

    // Unknown ref fails with the standard stale-element error.
    let missing = render_snapshot(
        &tree,
        &mut refs,
        SnapshotOptions {
            root_ref: Some("e999"),
            query: None,
            budget: 32_000,
        },
    );
    assert!(missing.is_err());
}

#[test]
fn real_rune_runtime_supports_inspect_focus_type_press_and_scroll() {
    let mut rt = Runtime::new(
        RealUiState {
            input: TextEdit::new("old value"),
            presses: Vec::new(),
        },
        real_ui_view,
        (400.0, 300.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let a11y = rt.accessibility_json();
    let tree = CapturedTree::from_accessibility_json(&a11y).unwrap();
    let mut refs = RefStore::default();
    let rendered = render_snapshot(
        &tree,
        &mut refs,
        SnapshotOptions {
            root_ref: None,
            query: None,
            budget: 32_000,
        },
    )
    .unwrap();
    assert!(rendered.text.contains("textbox \"Message composer\""));
    assert!(rendered.text.contains("button \"Send message\""));

    let composer_ref = rendered
        .text
        .lines()
        .find(|line| line.contains("textbox \"Message composer\""))
        .and_then(extract_ref)
        .unwrap();
    let composer_target = refs.get(&composer_ref).unwrap();
    assert_eq!(composer_target.key.as_deref(), Some("composer-field"));
    assert!(composer_target.editable);

    // Step 1: focus the text field via Tx::focus + frame commit.
    let key = composer_target.key.clone().unwrap();
    rt.update(|_, tx| tx.focus(key, false));
    rt.frame(0.0);
    assert_eq!(rt.presented_focus_key(), Some("composer-field"));

    // Step 2: type with clear=true via Tx::send_key -> replaces "old value".
    let replace_events = keys::text_key_events("hello rune", true);
    rt.update(|_, tx| {
        for ev in replace_events {
            tx.send_key(ev);
        }
    });
    rt.frame(0.0);
    assert_eq!(rt.state.input.text, "hello rune");

    // Step 3: type with clear=false -> appends.
    let append_events = keys::text_key_events("!", false);
    rt.update(|_, tx| {
        for ev in append_events {
            tx.send_key(ev);
        }
    });
    rt.frame(0.0);
    assert_eq!(rt.state.input.text, "hello rune!");

    // Step 4: focus button + press Enter via Tx::focus then Tx::send_key.
    rt.update(|_, tx| tx.focus("submit-btn", true));
    rt.frame(0.0);
    assert_eq!(rt.presented_focus_key(), Some("submit-btn"));
    let enter = keys::parse_chord("Enter").unwrap();
    rt.update(|_, tx| tx.send_key(enter));
    rt.frame(0.0);
    assert_eq!(rt.state.presses, ["enter"]);

    // Step 5: scroll keyed scroll container via Tx::scroll_to_instant.
    let (scroll_key, [x, y, max_y]) = tree.first_scrollable_key().unwrap();
    assert_eq!(scroll_key, "items-list");
    assert!(max_y > 0.0);
    let target_y = (y + 120.0).min(max_y);
    rt.update(|_, tx| tx.scroll_to_instant(scroll_key, x, target_y));
    rt.frame(0.0);
    let after = CapturedTree::from_accessibility_json(&rt.accessibility_json()).unwrap();
    let (_, [_, moved_y, _]) = after.first_scrollable_key().unwrap();
    assert!(
        moved_y > y,
        "expected scroll_to_instant to advance y from {y} to {moved_y}"
    );
}

#[test]
fn targets_status_context_document_fencing_and_refusals_follow_bridge_contract() {
    let bridge = Arc::new(AutomationBridge::default());
    let registry = super::windows::SecondaryWindows::default();
    let identity = test_identity();

    // Before ready: status reports starting and targets lists no windows.
    let initial = registry
        .handle(
            &bridge,
            "developer.targets",
            &json!({}),
            &identity,
            future(),
            &never_cancelled,
        )
        .unwrap();
    assert_eq!(initial["status"]["state"], "starting");
    assert_eq!(initial["status"]["nativeIdentity"], "rune:0123456789abcdef");
    assert_eq!(initial["status"]["runId"], "run-test-1");
    assert_eq!(initial["windows"], json!([]));

    // Mark window ready, focused, and attach a drawing dispatcher.
    let tree_json = json!({
        "role": "window",
        "children": [
            { "role": "button", "name": "Approve", "key": "approve-btn", "actions": ["click", "focus"] },
            { "role": "text-input", "name": "Filter", "key": "filter-input", "actions": ["focus", "set-value"] }
        ]
    });
    bridge.set_dispatcher(Arc::new(SyncStateDispatcher::with_static_frame(
        bridge.clone(),
        tree_json,
        None,
    )));
    bridge.mark_ready("win-1-abc".into(), "doc-1-xyz".into());
    bridge.set_focused(true);

    let targets = registry
        .handle(
            &bridge,
            "developer.targets",
            &json!({}),
            &identity,
            future(),
            &never_cancelled,
        )
        .unwrap();
    assert_eq!(targets["status"]["state"], "ready");
    assert_eq!(targets["status"]["windowId"], "main");
    assert_eq!(targets["status"]["windowInstance"], "win-1-abc");
    assert_eq!(targets["windows"].as_array().unwrap().len(), 1);
    assert_eq!(targets["windows"][0]["focused"], true);
    assert_eq!(targets["windows"][0]["state"], "open");

    // Mismatched windowInstance reports starting on developer.status.
    let mismatch = bridge.handle_request(
        "developer.status",
        &json!({ "runId": "run-test-1", "windowId": "main", "windowInstance": "win-stale" }),
        &identity,
        future(),
        &never_cancelled,
    );
    assert_eq!(mismatch["status"]["state"], "starting");

    // `context` returns windowId, windowInstance, sessionOpen, and document.
    let context = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-1-abc",
            "sessionID": "ses-1",
            "command": { "action": "context" }
        }),
        &identity,
        future(),
        &never_cancelled,
    );
    assert_eq!(context["context"]["windowId"], "main");
    assert_eq!(context["context"]["windowInstance"], "win-1-abc");
    assert_eq!(context["context"]["sessionOpen"], false);
    assert_eq!(context["document"], "doc-1-xyz");

    // `inspect` returns snapshot, collapsed, diagnostics, context, and document.
    let inspected = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-1-abc",
            "sessionID": "ses-1",
            "command": { "action": "inspect" }
        }),
        &identity,
        future(),
        &never_cancelled,
    );
    assert_eq!(inspected["document"], "doc-1-xyz");
    assert_eq!(inspected["diagnostics"], json!([]));
    assert_eq!(inspected["target"]["id"], "main");
    assert_eq!(inspected["target"]["title"], "CodeNomad Rune");
    assert_eq!(inspected["target"]["url"], "rune://main");
    assert!(inspected["context"].get("sessionOpen").is_none());
    let snap = inspected["snapshot"].as_str().unwrap();
    let btn_ref = snap
        .lines()
        .find(|line| line.contains("button \"Approve\""))
        .and_then(extract_ref)
        .unwrap();

    // Stale document fencing returns stage="document".
    let stale_doc = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-1-abc",
            "document": "doc-old",
            "command": { "action": "inspect", "ref": btn_ref }
        }),
        &identity,
        future(),
        &never_cancelled,
    );
    assert_eq!(stale_doc["stage"], "document");
    assert!(stale_doc["error"].is_string());

    // Wrong target returns stage="target".
    let stale_target = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-other",
            "windowId": "main",
            "windowInstance": "win-1-abc",
            "command": { "action": "context" }
        }),
        &identity,
        future(),
        &never_cancelled,
    );
    assert_eq!(stale_target["stage"], "target");

    // Without an attached live driver, pointer click and screenshot fail cleanly.
    let click = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-1-abc",
            "document": "doc-1-xyz",
            "command": { "action": "click", "ref": btn_ref }
        }),
        &identity,
        future(),
        &never_cancelled,
    );
    assert!(
        click["error"]
            .as_str()
            .unwrap()
            .contains("live window driver is not attached")
    );

    let screenshot = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-1-abc",
            "document": "doc-1-xyz",
            "command": { "action": "screenshot" }
        }),
        &identity,
        future(),
        &never_cancelled,
    );
    assert!(
        screenshot["error"]
            .as_str()
            .unwrap()
            .contains("live window driver is not attached")
    );

    // Closing the window marks status starting again.
    bridge.mark_closed();
    let closed = bridge.handle_request(
        "developer.status",
        &json!({}),
        &identity,
        future(),
        &never_cancelled,
    );
    assert_eq!(closed["status"]["state"], "starting");
}

#[test]
fn wait_detects_async_text_appearance_disappearance_and_expiry() {
    let bridge = Arc::new(AutomationBridge::default());
    let identity = test_identity();
    bridge.mark_ready("win-2".into(), "doc-2".into());
    bridge.publish_accessibility_json(&json!({
        "role": "window",
        "children": [{ "role": "label", "name": "Loading..." }]
    }));

    // Spawn a thread that updates the tree to "Ready now" after 40 ms.
    let writer = bridge.clone();
    let handle = thread::spawn(move || {
        thread::sleep(Duration::from_millis(40));
        writer.publish_accessibility_json(&json!({
            "role": "window",
            "children": [{ "role": "label", "name": "Ready now" }]
        }));
    });

    let appeared = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-2",
            "document": "doc-2",
            "command": { "action": "wait", "text": "Ready now", "gone": false, "timeout": 1000 }
        }),
        &identity,
        future(),
        &never_cancelled,
    );
    handle.join().unwrap();
    assert_eq!(appeared["found"], true);
    assert!(appeared["waitedMs"].as_u64().is_some());

    // Waiting for "Loading..." with gone=true succeeds on the fresh "Ready now" frame.
    bridge.set_dispatcher(Arc::new(SyncStateDispatcher::with_static_frame(
        bridge.clone(),
        json!({
            "role": "window",
            "children": [{ "role": "label", "name": "Ready now" }]
        }),
        None,
    )));
    let gone = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-2",
            "document": "doc-2",
            "command": { "action": "wait", "text": "Loading...", "gone": true, "timeout": 500 }
        }),
        &identity,
        future(),
        &never_cancelled,
    );
    assert_eq!(gone["found"], false);
    assert!(gone["waitedMs"].as_u64().is_some());

    // Expired deadline returns immediate refusal without waiting.
    let expired = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-2",
            "document": "doc-2",
            "command": { "action": "wait", "text": "Never", "gone": false, "timeout": 5000 }
        }),
        &identity,
        Instant::now() - Duration::from_millis(1),
        &never_cancelled,
    );
    assert_eq!(expired["error"], "Native request expired before execution");
}

#[test]
fn custom_live_driver_extension_point_plugs_click_and_screenshot_cleanly() {
    struct FakeDriver {
        clicked: AtomicBool,
    }
    impl LiveDriver for FakeDriver {
        fn inject_pointer(
            &self,
            action: &PointerAction,
            _expires: Instant,
            _cancelled: &(dyn Fn() -> bool + Sync),
        ) -> Result<(), String> {
            if matches!(action, PointerAction::Click { .. }) {
                self.clicked.store(true, Ordering::SeqCst);
            }
            Ok(())
        }
        fn capture_png(
            &self,
            _expires: Instant,
            _cancelled: &(dyn Fn() -> bool + Sync),
        ) -> Result<Vec<u8>, String> {
            Ok(vec![0x89, b'P', b'N', b'G'])
        }
    }

    let bridge = Arc::new(AutomationBridge::default());
    let driver = Arc::new(FakeDriver {
        clicked: AtomicBool::new(false),
    });
    let identity = test_identity();
    bridge.set_live_driver(driver.clone());
    bridge.set_dispatcher(Arc::new(SyncStateDispatcher::with_static_frame(
        bridge.clone(),
        json!({
            "role": "window",
            "children": [{ "role": "button", "name": "Run", "key": "run-btn", "actions": ["click"] }]
        }),
        None,
    )));
    bridge.mark_ready("win-3".into(), "doc-3".into());

    let inspected = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-3",
            "command": { "action": "inspect" }
        }),
        &identity,
        future(),
        &never_cancelled,
    );
    let btn_ref = extract_ref(inspected["snapshot"].as_str().unwrap()).unwrap();

    let click = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-3",
            "document": "doc-3",
            "command": { "action": "click", "ref": btn_ref }
        }),
        &identity,
        future(),
        &never_cancelled,
    );
    assert_eq!(click, json!({}));
    assert!(driver.clicked.load(Ordering::SeqCst));

    let shot = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-3",
            "document": "doc-3",
            "command": { "action": "screenshot" }
        }),
        &identity,
        future(),
        &never_cancelled,
    );
    assert_eq!(shot["image"]["mime"], "image/png");
    assert_eq!(shot["image"]["data"], "iVBORw==");
}

fn extract_ref(line: &str) -> Option<String> {
    let start = line.find("[e")? + 1;
    let end = line[start..].find(']')? + start;
    Some(line[start..end].to_owned())
}

#[test]
fn stale_frame_is_refused_and_timeout_zero_checks_fresh_tree_once() {
    let bridge = Arc::new(AutomationBridge::default());
    let identity = test_identity();
    bridge.mark_ready("win-stale-1".into(), "doc-stale-1".into());
    bridge.publish_accessibility_json(&json!({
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
fn focus_waits_across_animating_frames_and_concurrent_waits_never_deadlock() {
    let bridge = Arc::new(AutomationBridge::default());
    let identity = test_identity();
    let initial_a11y = json!({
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
        let a11y = json!({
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
fn real_rune_runtime_multiline_type_never_fires_enter_submit_handler() {
    let mut rt = Runtime::new(
        RealUiState {
            input: TextEdit::new(""),
            presses: Vec::new(),
        },
        |s: &RealUiState, _| {
            col().full_width().full_height().child(
                layout::input(&s.input)
                    .key("single-line")
                    .label("Subject")
                    .on_edit(|st: &mut RealUiState| &mut st.input)
                    .on_key(|st: &mut RealUiState, ev, _| {
                        if ev.key == Key::Enter {
                            st.presses.push("submitted".into());
                            true
                        } else {
                            false
                        }
                    }),
            )
        },
        (320.0, 120.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.update(|_, tx| tx.focus("single-line", false));
    rt.frame(0.0);

    let events = keys::text_key_events("hello\nworld", true);
    rt.update(|_, tx| {
        for ev in events {
            tx.send_key(ev);
        }
    });
    rt.frame(0.0);
    assert!(
        rt.state.presses.is_empty(),
        "type with newline must not trigger Enter submit handler"
    );
    assert!(rt.state.input.text.contains("hello"));
    assert!(rt.state.input.text.contains("world"));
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
fn covered_window_refuses_stale_after_demand_drops_and_abandoned_dispatch_never_runs_late() {
    let bridge = Arc::new(AutomationBridge::default());
    let identity = test_identity();
    bridge.mark_ready("win-skip-1".into(), "doc-skip-1".into());
    bridge.publish_accessibility_json(&json!({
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
fn duplicate_rune_keys_get_distinct_refs_and_reference_result_shapes() {
    let bridge = Arc::new(AutomationBridge::default());
    let identity = test_identity();
    let dup_a11y = json!({
        "role": "window",
        "children": [
            {
                "role": "text-input",
                "name": "First input",
                "value": "one",
                "key": "shared-field",
                "actions": ["focus", "set-value"]
            },
            {
                "role": "text-input",
                "name": "Second input",
                "value": "two",
                "key": "shared-field",
                "actions": ["focus", "set-value"]
            },
            {
                "role": "scroll-view",
                "key": "shared-scroll",
                "scroll": [0.0, 0.0, 200.0],
                "children": [{ "role": "label", "name": "Alpha" }]
            },
            {
                "role": "scroll-view",
                "key": "shared-scroll",
                "scroll": [0.0, 0.0, 200.0],
                "children": [{ "role": "label", "name": "Beta" }]
            },
            {
                "role": "button",
                "name": "Unique Action",
                "key": "unique-btn",
                "states": ["focused"],
                "actions": ["focus", "click"]
            }
        ]
    });
    bridge.set_dispatcher(Arc::new(SyncStateDispatcher::with_static_frame(
        bridge.clone(),
        dup_a11y,
        Some("unique-btn".into()),
    )));
    bridge.mark_ready("win-dup-1".into(), "doc-dup-1".into());

    let inspected = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-dup-1",
            "command": { "action": "inspect" }
        }),
        &identity,
        future(),
        &never_cancelled,
    );
    let snap = inspected["snapshot"].as_str().expect("snapshot text");
    let first_ref = snap
        .lines()
        .find(|line| line.contains("First input"))
        .and_then(extract_ref)
        .expect("first ref");
    let second_ref = snap
        .lines()
        .find(|line| line.contains("Second input"))
        .and_then(extract_ref)
        .expect("second ref");
    assert_ne!(
        first_ref, second_ref,
        "duplicate Rune keys must receive distinct refs"
    );

    // Expanding the second duplicate ref must show the second element, not the first.
    let second_sub = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-dup-1",
            "document": "doc-dup-1",
            "command": { "action": "inspect", "ref": second_ref }
        }),
        &identity,
        future(),
        &never_cancelled,
    );
    let second_snap = second_sub["snapshot"].as_str().expect("subtree snapshot");
    assert!(second_snap.contains("Second input"));
    assert!(!second_snap.contains("First input"));

    // Ambiguous duplicate keys must refuse focus/type/scroll cleanly instead of hitting the first node.
    let dup_type = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-dup-1",
            "document": "doc-dup-1",
            "command": { "action": "type", "ref": second_ref, "text": "hello", "clear": true }
        }),
        &identity,
        future(),
        &never_cancelled,
    );
    assert!(
        dup_type["error"]
            .as_str()
            .is_some_and(|msg| msg.contains("shares Rune key \"shared-field\"")),
        "expected duplicate-key type refusal, got {dup_type}"
    );

    let beta_ref = snap
        .lines()
        .find(|line| line.contains("Beta"))
        .and_then(extract_ref)
        .expect("Beta ref");
    let dup_scroll = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-dup-1",
            "document": "doc-dup-1",
            "command": { "action": "scroll", "ref": beta_ref, "direction": "down", "amount": 50 }
        }),
        &identity,
        future(),
        &never_cancelled,
    );
    assert!(
        dup_scroll["error"]
            .as_str()
            .is_some_and(|msg| msg.contains("shares Rune key \"shared-scroll\"")),
        "expected duplicate-key scroll refusal, got {dup_scroll}"
    );

    // `press` returns `{ "focused": ... }` matching reference hosts.
    let pressed = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-dup-1",
            "document": "doc-dup-1",
            "command": { "action": "press", "key": "Enter" }
        }),
        &identity,
        future(),
        &never_cancelled,
    );
    assert_eq!(pressed["focused"], "button \"Unique Action\"");

    // `wait` timeouts match the exact reference wording with JSON-quoted text.
    let missing = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-dup-1",
            "document": "doc-dup-1",
            "command": { "action": "wait", "text": "Missing", "gone": false, "timeout": 0 }
        }),
        &identity,
        future(),
        &never_cancelled,
    );
    assert_eq!(missing["error"], "\"Missing\" did not appear within 0 ms");

    let still_shown = bridge.handle_request(
        "developer.execute",
        &json!({
            "runId": "run-test-1",
            "windowId": "main",
            "windowInstance": "win-dup-1",
            "document": "doc-dup-1",
            "command": { "action": "wait", "text": "Alpha", "gone": true, "timeout": 0 }
        }),
        &identity,
        future(),
        &never_cancelled,
    );
    assert_eq!(still_shown["error"], "\"Alpha\" is still shown after 0 ms");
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

#[test]
fn covered_window_inspect_retries_transparently_until_covered_draw_publishes() {
    use std::sync::atomic::AtomicUsize;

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
                self.bridge.publish_accessibility_json(&json!({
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
    bridge.publish_accessibility_json(&json!({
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
    use std::sync::atomic::AtomicUsize;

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
                worker_bridge.live_channel.abort_all("headless-complete");
                frames_worker.fetch_add(1, Ordering::Relaxed);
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
