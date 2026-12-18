//! Keyboard and focus actions (`press`, `type`) and key/focus helpers for live Rune automation.
use super::super::{AutomationBridge, PointerAction, keys, snapshot::RefTarget};
use super::{FOCUS_SETTLE_TIMEOUT, action_error, require_ref, snapshot_error};
use rune::{Key, KeyEvent, Mods};
use serde_json::{Value, json};
use std::time::Instant;

pub(super) fn run_press(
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
    if bridge.is_closed() {
        return json!({});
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

pub(super) fn run_type(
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

pub(super) fn focus_ref(
    bridge: &AutomationBridge,
    target: &RefTarget,
    ring: bool,
    expires: Instant,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<(), Value> {
    if !target.focusable {
        return Err(action_error("Target element is not focusable"));
    }
    if target.disabled {
        return Err(action_error("Target element is disabled"));
    }

    let status_header = target
        .identity
        .strip_prefix(rune_theme_codenomad::automation::STATUS_TRIGGER_ID_PREFIX);
    // Rune focuses a group's first focusable descendant. Use the uniquely keyed header
    // for a Status trigger rather than activating its accordion with a pointer click.
    let focus_key =
        status_header.or_else(|| target.key.as_deref().filter(|_| !target.key_ambiguous));
    let Some(focus_key) = focus_key else {
        if ring {
            return focus_by_keyboard(bridge, target, expires, cancelled);
        }
        // Only `type` can use a pointer to place the caret in an editable field.
        return bridge
            .live_driver()
            .inject_pointer(
                &PointerAction::Click {
                    target: target.clone(),
                    right_button: false,
                },
                expires,
                cancelled,
            )
            .map_err(|message| {
                if let Some(ref dup_key) = target.key
                    && target.key_ambiguous
                {
                    action_error(&format!(
                        "Target element shares Rune key {} with another element in the page and could not be focused via live pointer ({message})",
                        Value::from(dup_key.as_str())
                    ))
                } else {
                    action_error(&message)
                }
            });
    };

    let _demand = bridge.hold_inspect_demand();
    let confirmed_key = status_header.map_or(focus_key, |_| target.identity.as_str());
    let focus_key = focus_key.to_owned();
    let _ = bridge.dispatch_tx(
        move |tx| {
            tx.focus(focus_key, ring);
            tx.request_urgent_frame();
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
        if !stale && cur_focus.as_deref() == Some(confirmed_key) {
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
    if !stale && cur_focus.as_deref() == Some(confirmed_key) {
        return Ok(());
    }
    Err(action_error("Target element did not accept keyboard focus"))
}

// Rune's key-based focus cannot distinguish repeated keys. Follow native tab order,
// checking the exact accessibility node before sending the requested key.
fn focus_by_keyboard(
    bridge: &AutomationBridge,
    target: &RefTarget,
    expires: Instant,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<(), Value> {
    let mut visited = std::collections::HashSet::new();
    let deadline = expires.min(Instant::now() + FOCUS_SETTLE_TIMEOUT);
    loop {
        let tree = bridge
            .ensure_fresh_tree(expires, cancelled)
            .map_err(snapshot_error)?;
        let Some(node) = tree.root.find_by_identity(&target.identity) else {
            return Err(action_error(&format!(
                "{} is no longer in the page; inspect again",
                target.ref_id
            )));
        };
        if node.states.iter().any(|state| state == "disabled") {
            return Err(action_error("Target element is disabled"));
        }
        let focus = tree.root.focused_node();
        if focus.is_some_and(|node| node.identity == target.identity) {
            return Ok(());
        }
        // Editors can consume Tab as input. Stop at such a field or a focus cycle.
        if Instant::now() >= deadline
            || focus.is_some_and(|node| node.actions.iter().any(|action| action == "set-value"))
            || !visited.insert(focus.map(|node| node.identity.clone()))
        {
            return Err(action_error("Target element did not accept keyboard focus"));
        }
        send_keys(
            bridge,
            vec![KeyEvent {
                key: Key::Tab,
                mods: Mods::default(),
            }],
            expires,
            cancelled,
        )?;
    }
}

pub(super) fn send_keys(
    bridge: &AutomationBridge,
    events: Vec<KeyEvent>,
    expires: Instant,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<(), Value> {
    let _demand = bridge.hold_inspect_demand();
    if bridge
        .live_driver()
        .inject_keys(&events, expires, cancelled)
        .map_err(|message| action_error(&message))?
    {
        return Ok(());
    }
    let gen_at_apply = bridge.dispatch_tx(
        move |tx| {
            for event in events {
                tx.send_key(event);
            }
            tx.request_urgent_frame();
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
