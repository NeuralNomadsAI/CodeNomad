//! Pointer and scroll actions (`scroll`, `click`, `hover`, `drag`) for live Rune automation.
use super::super::{AutomationBridge, PointerAction};
use super::{FOCUS_SETTLE_TIMEOUT, action_error, require_ref};
use serde_json::{Value, json};
use std::time::Instant;

pub(super) fn run_scroll(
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
    // Rune wheel deltas are positive when moving content right/down (opposite of scroll offset).
    let (dx, dy) = match direction {
        "up" => (0.0, amount),
        "down" => (0.0, -amount),
        "left" => (amount, 0.0),
        "right" => (-amount, 0.0),
        _ => return action_error("scroll direction must be up, down, left or right"),
    };

    let _demand = bridge.hold_inspect_demand();
    let target = if let Some(ref_id) = command
        .get("ref")
        .and_then(Value::as_str)
        .filter(|r| !r.is_empty())
    {
        match require_ref(bridge, ref_id, expires, cancelled) {
            Ok(target) => Some(target),
            Err(err) => return err,
        }
    } else {
        None
    };

    let fallback_point = if target.is_none() {
        match bridge.first_scrollable_center(expires, cancelled) {
            Ok(center) => center,
            Err(err) => return err,
        }
    } else {
        None
    };

    match bridge.live_driver().inject_wheel(
        target.as_ref(),
        fallback_point,
        dx,
        dy,
        expires,
        cancelled,
    ) {
        Ok(true) => return json!({}),
        Ok(false) => {}
        Err(message) => return action_error(&message),
    }

    let scroller = if let Some(target) = target {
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
        return action_error("No scrollable container found for target");
    };
    if ambiguous {
        return action_error(&format!(
            "Target scroll container shares Rune key {} with another element in the page and cannot be scrolled unambiguously",
            Value::from(key.as_str())
        ));
    }

    let (nx, ny) = match direction {
        "up" => (x, (y - amount).max(0.0)),
        "down" => (x, (y + amount).min(max_y.max(y))),
        "left" => ((x - amount).max(0.0), y),
        _ => (x + amount, y),
    };

    let gen_at_apply = match bridge.dispatch_tx(
        move |tx| {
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

pub(super) fn run_pointer_click(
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
    let _demand = bridge.hold_inspect_demand();
    let target = match require_ref(bridge, ref_id, expires, cancelled) {
        Ok(target) => target,
        Err(err) => return err,
    };
    let right_button = command.get("button").and_then(Value::as_str) == Some("right");
    match bridge.live_driver().inject_pointer(
        &PointerAction::Click {
            target,
            right_button,
        },
        expires,
        cancelled,
    ) {
        Ok(()) => json!({}),
        Err(message) => action_error(&message),
    }
}

pub(super) fn run_pointer_hover(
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
    let _demand = bridge.hold_inspect_demand();
    let target = match require_ref(bridge, ref_id, expires, cancelled) {
        Ok(target) => target,
        Err(err) => return err,
    };
    match bridge
        .live_driver()
        .inject_pointer(&PointerAction::Hover { target }, expires, cancelled)
    {
        Ok(()) => json!({}),
        Err(message) => action_error(&message),
    }
}

pub(super) fn run_pointer_drag(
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
    let _demand = bridge.hold_inspect_demand();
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
        .inject_pointer(&PointerAction::Drag { from, to }, expires, cancelled)
    {
        Ok(()) => json!({}),
        Err(message) => action_error(&message),
    }
}
