use super::super::{AutomationBridge, LiveDriver, PointerAction, windows::SecondaryWindows};
use super::{SyncStateDispatcher, extract_ref, future, never_cancelled, test_identity};
use serde_json::json;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

#[test]
fn targets_status_context_document_fencing_and_refusals_follow_bridge_contract() {
    let bridge = Arc::new(AutomationBridge::default());
    let registry = SecondaryWindows::default();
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
    let tree_json = rune::rune_json::json!({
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
    assert_eq!(inspected["target"]["title"], "CodeNomad");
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
    bridge.publish_accessibility_json(&rune::rune_json::json!({
        "role": "window",
        "children": [{ "role": "label", "name": "Loading..." }]
    }));

    // Spawn a thread that updates the tree to "Ready now" after 40 ms.
    let writer = bridge.clone();
    let handle = thread::spawn(move || {
        thread::sleep(Duration::from_millis(40));
        writer.publish_accessibility_json(&rune::rune_json::json!({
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
        rune::rune_json::json!({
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
        rune::rune_json::json!({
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

#[test]
fn duplicate_rune_keys_get_distinct_refs_and_reference_result_shapes() {
    let bridge = Arc::new(AutomationBridge::default());
    let identity = test_identity();
    let dup_a11y = rune::rune_json::json!({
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
