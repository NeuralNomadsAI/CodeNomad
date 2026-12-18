//! Action execution for `developer.execute` on a live Rune desktop window.
mod keyboard;
mod observe;
mod pointer;
mod select;

use super::{AutomationBridge, HostIdentity, SnapshotRequestError, snapshot::RefTarget};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const FOCUS_SETTLE_TIMEOUT: Duration = Duration::from_millis(400);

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
        "context" => observe::run_context(bridge, session_id, expires, cancelled),
        "inspect" => observe::run_inspect(bridge, command, session_id, expires, cancelled),
        "wait" => observe::run_wait(bridge, command, expires, cancelled),
        "press" => keyboard::run_press(bridge, command, expires, cancelled),
        "type" => keyboard::run_type(bridge, command, expires, cancelled),
        "scroll" => pointer::run_scroll(bridge, command, expires, cancelled),
        "click" => pointer::run_pointer_click(bridge, command, expires, cancelled),
        "hover" => pointer::run_pointer_hover(bridge, command, expires, cancelled),
        "drag" => pointer::run_pointer_drag(bridge, command, expires, cancelled),
        "select" => select::run_select(bridge, command, expires, cancelled),
        "screenshot" => observe::run_screenshot(bridge, expires, cancelled),
        _ => action_error("Unsupported native automation action"),
    };
    if matches!(action, "context" | "inspect" | "screenshot")
        && let Err(gone) = bridge.verify_target(identity, params)
    {
        return gone;
    }
    result
}

fn require_ref(
    bridge: &AutomationBridge,
    ref_id: &str,
    expires: Instant,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<RefTarget, Value> {
    bridge.lookup_live_ref(ref_id, expires, cancelled)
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
