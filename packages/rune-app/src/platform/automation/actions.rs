//! Action execution for `developer.execute` on a live Rune desktop window.
use super::{
    AutomationBridge, HostIdentity, PointerAction, SnapshotRequestError, WindowContext, keys,
    snapshot::{DEFAULT_SNAPSHOT_BUDGET, RefTarget, SnapshotOptions, render_snapshot},
};
use rune::KeyEvent;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const FOCUS_SETTLE_TIMEOUT: Duration = Duration::from_millis(400);
const WAIT_POLL_INTERVAL: Duration = Duration::from_millis(50);

pub(super) fn execute(
    bridge: &AutomationBridge,
    identity: &HostIdentity,
    params: &Value,
    expires: Instant,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Value {
    if cancelled() || Instant::now() >= expires {
        return action_error("Native request expired before execution");
    }
    let Some(command) = params.get("command").and_then(Value::as_object) else {
        return action_error("Native automation command is missing");
    };
    let Some(action) = command.get("action").and_then(Value::as_str) else {
        return action_error("Native automation action is missing");
    };

    if let Err(err) = bridge.verify_target(identity, params) {
        return err;
    }

    let expected_document = params
        .get("document")
        .and_then(Value::as_str)
        .filter(|doc| !doc.is_empty());
    if let Some(expected) = expected_document
        && let Err(err) = bridge.verify_document(expected)
    {
        return err;
    }

    let session_id = params.get("sessionID").and_then(Value::as_str);

    match action {
        "context" => run_context(bridge, session_id, expires, cancelled),
        "inspect" => run_inspect(bridge, command, session_id, expires, cancelled),
        "wait" => run_wait(bridge, command, expires, cancelled),
        "press" => run_press(bridge, command, expires, cancelled),
        "type" => run_type(bridge, command, expires, cancelled),
        "scroll" => run_scroll(bridge, command, expires, cancelled),
        "click" => run_pointer_click(bridge, command, expires, cancelled),
        "hover" => run_pointer_hover(bridge, command, expires, cancelled),
        "drag" => run_pointer_drag(bridge, command, expires, cancelled),
        "select" => run_select(bridge, command, expires, cancelled),
        "screenshot" => run_screenshot(bridge),
        _ => action_error("Unsupported native automation action"),
    }
}

fn run_context(
    bridge: &AutomationBridge,
    session_id: Option<&str>,
    expires: Instant,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Value {
    let Some(window) = bridge.active_window() else {
        return target_error("CodeNomad window is unavailable; inspect again");
    };
    let context = bridge
        .read_context(session_id, expires, cancelled)
        .unwrap_or_else(|| WindowContext::minimal(&window.window_id, &window.window_instance));
    json!({
        "context": context.to_json(true),
        "document": window.document_id,
    })
}

fn run_inspect(
    bridge: &AutomationBridge,
    command: &serde_json::Map<String, Value>,
    session_id: Option<&str>,
    expires: Instant,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Value {
    let root_ref = command
        .get("ref")
        .and_then(Value::as_str)
        .filter(|r| !r.is_empty());
    let query = command
        .get("query")
        .and_then(Value::as_str)
        .filter(|q| !q.trim().is_empty());

    let captured = match bridge.capture_fresh_snapshot(session_id, expires, cancelled) {
        Ok(captured) => captured,
        Err(err) => return snapshot_error(err),
    };

    let rendered = bridge.with_refs(|refs| {
        render_snapshot(
            &captured.tree,
            refs,
            SnapshotOptions {
                root_ref,
                query,
                budget: DEFAULT_SNAPSHOT_BUDGET,
            },
        )
    });
    let title = if captured.tree.root.name.is_empty() {
        "CodeNomad Rune"
    } else {
        captured.tree.root.name.as_str()
    };
    match rendered {
        Ok(rendered) => json!({
            "target": {
                "id": captured.context.window_id,
                "title": title,
                "url": format!("rune://{}", captured.context.window_id),
            },
            "snapshot": rendered.text,
            "collapsed": rendered.collapsed,
            "diagnostics": [],
            "context": captured.context.to_json(false),
            "document": captured.document_id,
        }),
        Err(message) => action_error(&message),
    }
}

fn run_wait(
    bridge: &AutomationBridge,
    command: &serde_json::Map<String, Value>,
    expires: Instant,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Value {
    let Some(text) = command
        .get("text")
        .and_then(Value::as_str)
        .filter(|t| !t.trim().is_empty())
    else {
        return action_error("wait requires text");
    };
    let gone = command
        .get("gone")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let timeout_ms = command
        .get("timeout")
        .and_then(Value::as_u64)
        .unwrap_or(5_000)
        .min(15_000);

    let started = Instant::now();
    let wait_deadline = (started + Duration::from_millis(timeout_ms)).min(expires);
    let _demand = bridge.hold_inspect_demand();

    // Flush any already-queued UI turn before judging the current frame so `wait` after `press`
    // or `type` observes the post-action UI rather than a pre-action frame.
    let barrier_deadline = expires.min(Instant::now() + Duration::from_millis(200));
    let barrier_gen = bridge.sync_ui_turn(barrier_deadline, cancelled);

    let mut checked_once = false;
    let mut observed_gen = barrier_gen.unwrap_or(0);

    loop {
        if cancelled() || Instant::now() >= expires {
            return action_error("Native request expired before execution");
        }
        match bridge.read_fresh_tree_for_wait(
            observed_gen,
            checked_once,
            wait_deadline,
            expires,
            timeout_ms == 0,
            cancelled,
        ) {
            Ok((frame_gen, tree)) => {
                checked_once = true;
                observed_gen = frame_gen;
                let present = tree.contains_text(text);
                if present != gone {
                    return json!({
                        "found": present,
                        "waitedMs": started.elapsed().as_millis() as u64,
                    });
                }
            }
            Err(SnapshotRequestError::Unavailable) => {
                return target_error("CodeNomad window is unavailable; inspect again");
            }
            Err(SnapshotRequestError::Expired) => {
                if Instant::now() >= expires {
                    return action_error("Native request expired before execution");
                }
                break;
            }
            Err(SnapshotRequestError::NoFrame | SnapshotRequestError::Stale) => {
                if Instant::now() >= wait_deadline {
                    break;
                }
            }
        }
        let now = Instant::now();
        if now >= wait_deadline {
            break;
        }
        let step = (wait_deadline - now).min(WAIT_POLL_INTERVAL);
        bridge.wait_for_frame_change(observed_gen, step, cancelled);
    }

    let quoted = Value::from(text).to_string();
    let message = if gone {
        format!("{quoted} is still shown after {timeout_ms} ms")
    } else {
        format!("{quoted} did not appear within {timeout_ms} ms")
    };
    action_error(&message)
}

fn run_press(
    bridge: &AutomationBridge,
    command: &serde_json::Map<String, Value>,
    expires: Instant,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Value {
    let Some(key_name) = command.get("key").and_then(Value::as_str) else {
        return action_error("press requires key");
    };
    let event = match keys::parse_chord(key_name) {
        Ok(event) => event,
        Err(message) => return action_error(&message),
    };

    let _demand = bridge.hold_inspect_demand();
    if let Some(ref_id) = command
        .get("ref")
        .and_then(Value::as_str)
        .filter(|r| !r.is_empty())
    {
        let target = match require_ref(bridge, ref_id, expires, cancelled) {
            Ok(target) => target,
            Err(err) => return err,
        };
        if let Err(err) = focus_ref(bridge, &target, true, expires, cancelled) {
            return err;
        }
    }

    if let Err(err) = send_keys(bridge, vec![event], expires, cancelled) {
        return err;
    }
    if bridge.describe_focused().is_none() {
        let _ = bridge.ensure_fresh_tree(expires, cancelled);
    }
    match bridge.describe_focused() {
        Some(focused) => json!({ "focused": focused }),
        None => action_error(
            "Key input was sent, but the current focus could not be read; inspect before retrying.",
        ),
    }
}

fn run_type(
    bridge: &AutomationBridge,
    command: &serde_json::Map<String, Value>,
    expires: Instant,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Value {
    let Some(ref_id) = command
        .get("ref")
        .and_then(Value::as_str)
        .filter(|r| !r.is_empty())
    else {
        return action_error("type requires ref: a ref from the latest inspection");
    };
    let Some(text) = command.get("text").and_then(Value::as_str) else {
        return action_error("type requires text");
    };
    let clear = command
        .get("clear")
        .and_then(Value::as_bool)
        .unwrap_or(true);

    let _demand = bridge.hold_inspect_demand();
    let target = match require_ref(bridge, ref_id, expires, cancelled) {
        Ok(target) => target,
        Err(err) => return err,
    };
    if !target.editable {
        return action_error("Target element is not an editable text field");
    }
    if target.disabled || target.read_only {
        return action_error("Target text field is disabled or read-only");
    }
    if let Err(err) = focus_ref(bridge, &target, false, expires, cancelled) {
        return err;
    }

    let events = keys::text_key_events(text, clear);
    if events.is_empty() {
        return json!({ "value": target.value });
    }
    if let Err(err) = send_keys(bridge, events, expires, cancelled) {
        return err;
    }
    match bridge.current_ref_target(ref_id) {
        Some(current) => json!({ "value": current.value }),
        None => action_error(
            "Text input was sent, but the field value could not be read; inspect before retrying.",
        ),
    }
}

fn run_scroll(
    bridge: &AutomationBridge,
    command: &serde_json::Map<String, Value>,
    expires: Instant,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Value {
    let Some(direction) = command.get("direction").and_then(Value::as_str) else {
        return action_error("scroll requires direction: up, down, left or right");
    };
    let amount = command
        .get("amount")
        .and_then(Value::as_f64)
        .unwrap_or(600.0)
        .clamp(1.0, 20_000.0) as f32;

    let _demand = bridge.hold_inspect_demand();
    let scroller = if let Some(ref_id) = command
        .get("ref")
        .and_then(Value::as_str)
        .filter(|r| !r.is_empty())
    {
        let target = match require_ref(bridge, ref_id, expires, cancelled) {
            Ok(target) => target,
            Err(err) => return err,
        };
        if let (Some(key), Some(scroll)) = (target.key.clone(), target.scroll) {
            Some((key, scroll, target.key_ambiguous))
        } else {
            target.scroll_ancestor_key.clone()
        }
    } else {
        match bridge.first_scrollable_key(expires, cancelled) {
            Ok(scroller) => scroller.map(|(k, s)| (k, s, false)),
            Err(err) => return err,
        }
    };

    let Some((key, [x, y, max_y], ambiguous)) = scroller else {
        return action_error(
            "Rune live wheel injection is not yet exposed by the window runtime; no keyed scroll container found for target",
        );
    };
    if ambiguous {
        return action_error(&format!(
            "Target scroll container shares Rune key {} with another element in the page and cannot be scrolled unambiguously; Rune live wheel injection is not yet exposed by the window runtime",
            Value::from(key.as_str())
        ));
    }

    let (nx, ny) = match direction {
        "up" => (x, (y - amount).max(0.0)),
        "down" => (x, (y + amount).min(max_y.max(y))),
        "left" => ((x - amount).max(0.0), y),
        "right" => (x + amount, y),
        _ => return action_error("scroll direction must be up, down, left or right"),
    };

    let _demand = bridge.hold_inspect_demand();
    let gen_at_apply = match bridge.dispatch_tx(
        move |_s, tx| {
            tx.scroll_to_instant(key, nx, ny);
            true
        },
        expires,
        cancelled,
    ) {
        Ok(gen_at_apply) => gen_at_apply,
        Err(err) => return err,
    };
    let settle_deadline = (Instant::now() + FOCUS_SETTLE_TIMEOUT).min(expires);
    let _ = bridge.wait_for_frame_change(
        gen_at_apply,
        settle_deadline.saturating_duration_since(Instant::now()),
        cancelled,
    );
    json!({})
}

fn run_pointer_click(
    bridge: &AutomationBridge,
    command: &serde_json::Map<String, Value>,
    expires: Instant,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Value {
    let Some(ref_id) = command
        .get("ref")
        .and_then(Value::as_str)
        .filter(|r| !r.is_empty())
    else {
        return action_error("click requires ref: a ref from the latest inspection");
    };
    let target = match require_ref(bridge, ref_id, expires, cancelled) {
        Ok(target) => target,
        Err(err) => return err,
    };
    let right_button = command.get("button").and_then(Value::as_str) == Some("right");
    match bridge.live_driver().inject_pointer(&PointerAction::Click {
        target,
        right_button,
    }) {
        Ok(()) => json!({}),
        Err(message) => action_error(&message),
    }
}

fn run_pointer_hover(
    bridge: &AutomationBridge,
    command: &serde_json::Map<String, Value>,
    expires: Instant,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Value {
    let Some(ref_id) = command
        .get("ref")
        .and_then(Value::as_str)
        .filter(|r| !r.is_empty())
    else {
        return action_error("hover requires ref: a ref from the latest inspection");
    };
    let target = match require_ref(bridge, ref_id, expires, cancelled) {
        Ok(target) => target,
        Err(err) => return err,
    };
    match bridge
        .live_driver()
        .inject_pointer(&PointerAction::Hover { target })
    {
        Ok(()) => json!({}),
        Err(message) => action_error(&message),
    }
}

fn run_pointer_drag(
    bridge: &AutomationBridge,
    command: &serde_json::Map<String, Value>,
    expires: Instant,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Value {
    let Some(ref_id) = command
        .get("ref")
        .and_then(Value::as_str)
        .filter(|r| !r.is_empty())
    else {
        return action_error("drag requires ref: a ref from the latest inspection");
    };
    let Some(to_id) = command
        .get("to")
        .and_then(Value::as_str)
        .filter(|r| !r.is_empty())
    else {
        return action_error("drag requires to: a ref from the latest inspection");
    };
    let from = match require_ref(bridge, ref_id, expires, cancelled) {
        Ok(target) => target,
        Err(err) => return err,
    };
    let to = match require_ref(bridge, to_id, expires, cancelled) {
        Ok(target) => target,
        Err(err) => return err,
    };
    match bridge
        .live_driver()
        .inject_pointer(&PointerAction::Drag { from, to })
    {
        Ok(()) => json!({}),
        Err(message) => action_error(&message),
    }
}

fn run_select(
    bridge: &AutomationBridge,
    command: &serde_json::Map<String, Value>,
    expires: Instant,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Value {
    let Some(ref_id) = command
        .get("ref")
        .and_then(Value::as_str)
        .filter(|r| !r.is_empty())
    else {
        return action_error("select requires ref: a ref from the latest inspection");
    };
    let target = match require_ref(bridge, ref_id, expires, cancelled) {
        Ok(target) => target,
        Err(err) => return err,
    };
    let values = command
        .get("values")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    match bridge.live_driver().inject_pointer(&PointerAction::Select {
        target,
        values: values.clone(),
    }) {
        Ok(()) => json!({ "selected": values }),
        Err(message) => action_error(&message),
    }
}

fn run_screenshot(bridge: &AutomationBridge) -> Value {
    match bridge.live_driver().capture_png() {
        Ok(png) => {
            use base64::Engine as _;
            let encoded = base64::engine::general_purpose::STANDARD.encode(png);
            json!({
                "image": {
                    "data": encoded,
                    "mime": "image/png",
                }
            })
        }
        Err(message) => action_error(&message),
    }
}

fn require_ref(
    bridge: &AutomationBridge,
    ref_id: &str,
    expires: Instant,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<RefTarget, Value> {
    bridge.lookup_live_ref(ref_id, expires, cancelled)
}

fn focus_ref(
    bridge: &AutomationBridge,
    target: &RefTarget,
    ring: bool,
    expires: Instant,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<(), Value> {
    let Some(key) = target.key.clone() else {
        return Err(action_error(
            "Target element has no Rune key and cannot be focused programmatically; Rune live pointer injection is not yet exposed by the window runtime",
        ));
    };
    if target.key_ambiguous {
        return Err(action_error(&format!(
            "Target element shares Rune key {} with another element in the page and cannot be focused unambiguously; Rune live pointer injection is not yet exposed by the window runtime",
            Value::from(key.as_str())
        )));
    }
    if !target.focusable {
        return Err(action_error("Target element is not focusable"));
    }
    if target.disabled {
        return Err(action_error("Target element is disabled"));
    }

    let _demand = bridge.hold_inspect_demand();
    let focus_key = key.clone();
    let _ = bridge.dispatch_tx(
        move |_s, tx| {
            tx.focus(focus_key, ring);
            true
        },
        expires,
        cancelled,
    )?;

    // Wait across any in-flight animation frames until focus lands on `key` or the settle budget
    // expires, rather than checking only the first frame that happens to finish.
    let settle_deadline = (Instant::now() + FOCUS_SETTLE_TIMEOUT).min(expires);
    loop {
        let (cur_gen, cur_focus, stale) = bridge.frame_focus_snapshot();
        if !stale && cur_focus.as_deref() == Some(key.as_str()) {
            return Ok(());
        }
        let remaining = settle_deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() || cancelled() {
            break;
        }
        if !bridge.wait_for_frame_change(cur_gen, remaining, cancelled) {
            break;
        }
    }
    let (_, cur_focus, stale) = bridge.frame_focus_snapshot();
    if !stale && cur_focus.as_deref() == Some(key.as_str()) {
        return Ok(());
    }
    Err(action_error("Target element did not accept keyboard focus"))
}

fn send_keys(
    bridge: &AutomationBridge,
    events: Vec<KeyEvent>,
    expires: Instant,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<(), Value> {
    let _demand = bridge.hold_inspect_demand();
    let gen_at_apply = bridge.dispatch_tx(
        move |_s, tx| {
            for event in events {
                tx.send_key(event);
            }
            true
        },
        expires,
        cancelled,
    )?;
    let settle_deadline = (Instant::now() + FOCUS_SETTLE_TIMEOUT).min(expires);
    let _ = bridge.wait_for_frame_change(
        gen_at_apply,
        settle_deadline.saturating_duration_since(Instant::now()),
        cancelled,
    );
    Ok(())
}

pub(super) fn snapshot_error(err: SnapshotRequestError) -> Value {
    match err {
        SnapshotRequestError::Unavailable => {
            target_error("CodeNomad window is unavailable; inspect again")
        }
        SnapshotRequestError::Expired => action_error("Native request expired before execution"),
        SnapshotRequestError::NoFrame => action_error("CodeNomad window has not drawn a frame yet"),
        SnapshotRequestError::Stale => action_error(
            "CodeNomad window accessibility tree is stale (window may be covered or minimised); inspect again after the window updates",
        ),
    }
}

pub(super) fn action_error(message: &str) -> Value {
    json!({ "error": message })
}

pub(super) fn target_error(message: &str) -> Value {
    json!({ "error": message, "stage": "target" })
}

pub(super) fn document_error(message: &str) -> Value {
    json!({ "error": message, "stage": "document" })
}
