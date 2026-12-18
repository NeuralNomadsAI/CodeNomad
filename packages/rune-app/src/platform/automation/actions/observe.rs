//! Observation actions (`context`, `inspect`, `wait`, `screenshot`) for live Rune automation.
use super::super::{
    AutomationBridge, MAIN_WINDOW_ID, SnapshotRequestError, WindowContext,
    snapshot::{DEFAULT_SNAPSHOT_BUDGET, SnapshotOptions, render_snapshot},
};
use super::{action_error, snapshot_error, target_error};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const WAIT_POLL_INTERVAL: Duration = Duration::from_millis(50);

pub(super) fn run_context(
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

pub(super) fn run_inspect(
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
    let title = if bridge.window_id != MAIN_WINDOW_ID || captured.tree.root.name.is_empty() {
        bridge.title.as_ref()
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

pub(super) fn run_wait(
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

pub(super) fn run_screenshot(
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
