//! Action execution for `developer.execute` on a live Rune desktop window.
use super::{
    AutomationBridge, HostIdentity, PointerAction, SnapshotRequestError, WindowContext, keys,
    snapshot::{DEFAULT_SNAPSHOT_BUDGET, RefTarget, SnapshotOptions, normalize, render_snapshot},
};
use rune::{Key, KeyEvent, Mods};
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

    let result = match action {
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
        "screenshot" => run_screenshot(bridge, expires, cancelled),
        _ => action_error("Unsupported native automation action"),
    };
    if matches!(action, "context" | "inspect" | "screenshot")
        && let Err(gone) = bridge.verify_target(identity, params)
    {
        return gone;
    }
    result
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
    let title = if bridge.window_id != super::MAIN_WINDOW_ID || captured.tree.root.name.is_empty() {
        bridge.title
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
            "diagnostics": bridge.diagnostics_logs(),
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
    let start_gen = bridge.frame_generation();
    let barrier_gen = bridge.sync_ui_turn(barrier_deadline, cancelled);

    let mut checked_once = false;
    let mut observed_gen = barrier_gen.unwrap_or_else(|| {
        if bridge.dispatcher().is_some() {
            start_gen
        } else {
            0
        }
    });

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
            Err(err @ (SnapshotRequestError::NoFrame | SnapshotRequestError::Stale)) => {
                if Instant::now() >= wait_deadline {
                    if !checked_once {
                        return snapshot_error(err);
                    }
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
    if values.is_empty() {
        return action_error(
            "select requires ref and values: the option labels or values to choose",
        );
    }

    let _demand = bridge.hold_inspect_demand();
    let target = match require_ref(bridge, ref_id, expires, cancelled) {
        Ok(target) => target,
        Err(err) => return err,
    };
    if target.disabled {
        return action_error(&format!("{ref_id} is disabled"));
    }
    if target.role == "option" {
        return action_error(&format!(
            "{ref_id} is an option; click it directly or call select on its combobox/listbox"
        ));
    }
    if !matches!(target.role.as_str(), "combobox" | "listbox") {
        return action_error(&format!(
            "{ref_id} is not a select or combobox; click it to open its menu, then click the option"
        ));
    }

    let driver = bridge.live_driver();
    let mut opened_by_us = false;
    if target.role == "combobox" && target.expanded != Some(true) {
        if let Err(message) = driver.inject_pointer(
            &PointerAction::Click {
                target: target.clone(),
                right_button: false,
            },
            expires,
            cancelled,
        ) {
            return action_error(&message);
        }
        opened_by_us = true;
        match driver.resolve_popup(&values, false, expires, cancelled) {
            Ok(Some(selected)) => return json!({ "selected": selected }),
            Ok(None) => {}
            Err(message) => return action_error(&message),
        }
    }

    let dismiss_if_opened = |opened: bool| {
        if opened {
            let _ = send_keys(
                bridge,
                vec![KeyEvent {
                    key: Key::Escape,
                    mods: Mods::default(),
                }],
                expires,
                cancelled,
            );
        }
    };

    let tree = match bridge.ensure_fresh_tree(expires, cancelled) {
        Ok(tree) => tree,
        Err(err) => {
            dismiss_if_opened(opened_by_us);
            return snapshot_error(err);
        }
    };
    let Some(listbox) = tree.find_select_listbox(&target) else {
        dismiss_if_opened(opened_by_us);
        return action_error(&format!(
            "{ref_id} did not open a selectable list of options"
        ));
    };

    let is_multiselect = listbox
        .states
        .iter()
        .any(|state| state == "multiselectable");
    if values.len() > 1 && !is_multiselect {
        dismiss_if_opened(opened_by_us);
        return action_error("Select does not support choosing multiple options");
    }

    let mut options = Vec::new();
    listbox.collect_options(&mut options);
    if options.is_empty() {
        dismiss_if_opened(opened_by_us);
        return action_error(&format!("{ref_id} has no selectable options"));
    }

    let mut planned = Vec::with_capacity(values.len());
    for wanted in &values {
        let matched = find_matching_option(&options, wanted);
        let Some(option) = matched else {
            dismiss_if_opened(opened_by_us);
            return action_error(&rune_theme_codenomad::automation::missing_option_error(
                wanted,
                ref_id,
                options
                    .iter()
                    .map(|option| (option.name.as_str(), option.value.as_str(), option.disabled)),
            ));
        };
        if option.disabled {
            dismiss_if_opened(opened_by_us);
            return action_error(&format!(
                "Option {} is disabled",
                Value::from(option.name.as_str())
            ));
        }
        if !planned.contains(&option) {
            planned.push(option);
        }
    }

    let mut chosen = Vec::with_capacity(planned.len());
    for (index, &planned_option) in planned.iter().enumerate() {
        let mut option = planned_option.clone();
        // Scroll option into view inside a long listbox if it has a unique key and sits outside
        // the listbox bounds.
        if let (Some(opt_key), Some(opt_bounds), Some(list_bounds)) = (
            option.key.clone().filter(|_| !option.key_ambiguous),
            option.bounds,
            listbox.bounds,
        ) {
            let outside_list = opt_bounds[1] < list_bounds[1]
                || opt_bounds[1] + opt_bounds[3] > list_bounds[1] + list_bounds[3];
            if outside_list {
                if let Ok(gen_at_apply) = bridge.dispatch_tx(
                    move |tx| {
                        tx.scroll_into_view(opt_key);
                        true
                    },
                    expires,
                    cancelled,
                ) {
                    let settle_deadline = (Instant::now() + FOCUS_SETTLE_TIMEOUT).min(expires);
                    let _ = bridge.wait_for_frame_change(
                        gen_at_apply,
                        settle_deadline.saturating_duration_since(Instant::now()),
                        cancelled,
                    );
                }
                if let Ok(refreshed) = bridge.ensure_fresh_tree(expires, cancelled)
                    && let Some(fresh_opt) =
                        refreshed.resolve_ref_target(&option.ref_id, &option.identity)
                {
                    option = fresh_opt;
                }
            }
        }
        let label = if !option.name.is_empty() {
            option.name.clone()
        } else {
            option.value.clone()
        };
        // A plain activation replaces the selection. Add subsequent options with
        // the listbox's primary-modifier keyboard gesture, even for disjoint rows.
        if index > 0 {
            let add = KeyEvent {
                key: Key::Enter,
                mods: keys::primary_mods(),
            };
            if let Err(err) = focus_ref(bridge, &option, true, expires, cancelled)
                .and_then(|()| send_keys(bridge, vec![add], expires, cancelled))
            {
                dismiss_if_opened(opened_by_us);
                return err;
            }
        } else if let Err(message) = driver.inject_pointer(
            &PointerAction::Click {
                target: option,
                right_button: false,
            },
            expires,
            cancelled,
        ) {
            dismiss_if_opened(opened_by_us);
            return action_error(&message);
        }
        chosen.push(label);
    }

    if is_multiselect {
        let current = match bridge.ensure_fresh_tree(expires, cancelled) {
            Ok(tree) => tree,
            Err(err) => return snapshot_error(err),
        };
        for option in &options {
            let confirmed = current
                .root
                .find_by_identity(&option.identity)
                .is_some_and(|node| {
                    node.states
                        .iter()
                        .any(|state| matches!(state.as_str(), "selected" | "checked"))
                        == planned.contains(&option)
                });
            if !confirmed {
                return action_error("Selection could not be confirmed; inspect again");
            }
        }
    }

    json!({ "selected": chosen })
}

fn find_matching_option<'a>(options: &'a [RefTarget], wanted: &str) -> Option<&'a RefTarget> {
    if let Some(exact) = options
        .iter()
        .find(|opt| opt.name == wanted || (!opt.value.is_empty() && opt.value == wanted))
    {
        return Some(exact);
    }
    let needle = normalize(wanted);
    options.iter().find(|opt| {
        normalize(&opt.name) == needle || (!opt.value.is_empty() && normalize(&opt.value) == needle)
    })
}

fn run_screenshot(
    bridge: &AutomationBridge,
    expires: Instant,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Value {
    match bridge.live_driver().capture_png(expires, cancelled) {
        Ok(png) => {
            if png.len() > rune_theme_codenomad::automation::SCREENSHOT_BYTES {
                return action_error(&format!(
                    "Screenshot exceeds {} byte limit",
                    rune_theme_codenomad::automation::SCREENSHOT_BYTES
                ));
            }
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

fn send_keys(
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

pub(super) fn snapshot_error(err: SnapshotRequestError) -> Value {
    match err {
        SnapshotRequestError::Unavailable => {
            target_error("CodeNomad window is unavailable; inspect again")
        }
        SnapshotRequestError::Expired => action_error("Native request expired before execution"),
        SnapshotRequestError::NoFrame => action_error("CodeNomad window layout is unavailable"),
        SnapshotRequestError::Stale => {
            action_error("CodeNomad window accessibility tree is stale; inspect again")
        }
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
