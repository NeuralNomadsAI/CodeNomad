//! Bounded HTTP readback for the current workspace occurrence. Mutations publish
//! their receipts before releasing the server's Mission control slot.
use super::super::v2_compat_calendars::launch_count;
use super::{JS_MAX, OpenedWorkspace, valid_id};
use serde_json::{Value, json};
use std::{collections::VecDeque, sync::Mutex};

struct Receipt {
    workspace: uuid::Uuid,
    host: String,
    value: Value,
}

type Receipts = Mutex<VecDeque<Receipt>>;
static CREATIONS: Receipts = Mutex::new(VecDeque::new());
static CONTROLS: Receipts = Mutex::new(VecDeque::new());

fn remember(store: &Receipts, opened: &OpenedWorkspace, value: Value) {
    let mut entries = store.lock().unwrap_or_else(|e| e.into_inner());
    if entries.len() >= 256 {
        entries.pop_front();
    }
    entries.push_back(Receipt { workspace: opened.workspace.id, host: opened.initial.clone(), value });
}

fn lookup(store: &Receipts, opened: &OpenedWorkspace, matches: impl Fn(&Value) -> bool) -> Option<Value> {
    let entries = store.lock().unwrap_or_else(|e| e.into_inner());
    let entry = entries.iter().rev().find(|r| {
        r.workspace == opened.workspace.id
            && r.host == opened.initial
            && matches(&r.value)
            && opened.owns_doc(&r.value["mission"])
    })?;
    Some(entry.value.clone())
}

pub(super) fn created(opened: &OpenedWorkspace, request: &str, digest: &str, mut response: Value) {
    response["requestId"] = json!(request);
    response["state"] = json!("created");
    response["acknowledgement"] = json!("replayed");
    response["digest"] = json!(digest);
    remember(&CREATIONS, opened, response);
}

pub(super) fn creation(opened: &OpenedWorkspace, request: &str) -> Option<(Value, String)> {
    let mut response = lookup(&CREATIONS, opened, |v| v["requestId"] == request)?;
    let digest = response.as_object_mut()?.remove("digest")?.as_str()?.to_owned();
    Some((response, digest))
}

fn last_run(doc: &Value) -> Option<&Value> {
    doc["runs"].as_array()?.last()
}

fn pass_identity(doc: &Value) -> Option<Value> {
    let run = last_run(doc)?;
    // An idle calendar can report different outcomes under the same Mission status.
    Some(json!([
        run["id"],
        run["trigger"],
        run["scheduleID"],
        run["shell"],
        run["startedAt"],
        run["status"],
        run["endedAt"],
        doc["launches"]
    ]))
}

// Start appends a manual pass before dispatch. The opening can settle it before
// the RPC returns, even if the coordinator could not receive the prompt.
pub(super) fn started_pass(before: &Value, doc: &Value) -> bool {
    let Some(previous) = before["runs"].as_array() else { return false };
    let Some((pass, retained)) = doc["runs"].as_array().and_then(|runs| runs.split_last()) else { return false };
    let Some(start) = pass["startedAt"].as_u64().filter(|&t| t <= JS_MAX) else { return false };
    let launches = before.get("launches").map_or_else(|| Some(launch_count(before)), Value::as_u64);
    let Some(count) = launches.filter(|&n| n < JS_MAX).map(|n| n + 1) else { return false };
    if doc["launches"] != count || !start_schedules(before, doc, count, start) {
        return false;
    }
    // A concurrent pause can produce the same public document as a failed
    // registration. Confirm only revisions attributable to the admitted pass.
    let outcome = match pass["status"].as_str() {
        Some("running") => doc["status"] == "running" && pass.get("endedAt").is_none(),
        Some("completed" | "failed") => {
            settled_status(doc, pass) && pass["endedAt"].as_u64().is_some_and(|end| (start..=JS_MAX).contains(&end))
        }
        _ => false,
    };
    outcome
        && matches!(before["status"].as_str(), Some("draft" | "idle" | "paused" | "completed" | "failed" | "stopped"))
        && (before["sessionID"].is_null() || before["sessionID"] == doc["sessionID"])
        && doc["sessionID"].as_str().is_some_and(|s| valid_id(s, 240))
        && before["createdAt"].is_number()
        && before["createdAt"] == doc["createdAt"]
        && pass["trigger"] == "manual"
        && pass.get("scheduleID").is_none()
        && pass["shell"] != true
        && pass["id"].as_str().is_some_and(|s| valid_id(s, 240))
        && previous.iter().all(|run| run["id"] != pass["id"] && run["status"] != "running")
        // The plugin trims its 30-run history after counting the admission.
        && retained == &previous[previous.len().saturating_sub(29)..]
}

// Check the admitted plan. A late one-shot may record a skipped tick without
// retiring any rules, so only require expiry evidence for an actual retirement.
fn start_schedules(before: &Value, doc: &Value, count: u64, start: u64) -> bool {
    let (Some(plan), Some(rules)) = (before["schedules"].as_array(), doc["schedules"].as_array()) else {
        return false;
    };
    if before.get("launchLimit") != doc.get("launchLimit")
        || before.get("launchEndsAt") != doc.get("launchEndsAt")
        || plan.len() != rules.len()
        || !plan.iter().zip(rules).all(|(prior, rule)| {
            ["id", "name", "kind", "trigger", "conditions", "prompt", "command"]
                .iter()
                .all(|&key| rule[key] == prior[key])
        })
    {
        return false;
    }
    let at_limit = match before.get("launchLimit") {
        None => false,
        Some(limit) if limit.as_u64().is_some_and(|max| max >= count) => *limit == count,
        _ => return false,
    };
    let deadline = before["launchEndsAt"].as_u64().filter(|&t| start < t && t <= JS_MAX);
    if before.get("launchEndsAt").is_some() && deadline.is_none() {
        return false;
    }
    if !at_limit && plan.iter().zip(rules).all(|(prior, rule)| prior["enabled"] == rule["enabled"]) {
        return true;
    }
    if !rules.iter().all(|rule| rule["enabled"] == false) {
        return false;
    }
    at_limit
        || deadline.is_some_and(|end| {
            plan.iter().zip(rules).any(|(prior, rule)| {
                prior["enabled"] == true
                    && rule["lastOutcome"] == "skipped"
                    && prior["lastTickAt"] != rule["lastTickAt"]
                    && rule["lastTickAt"].as_u64().is_some_and(|tick| {
                        tick >= end
                            && doc["updatedAt"].as_u64().is_some_and(|updated| tick <= updated && updated <= JS_MAX)
                    })
            })
        })
}

fn scheduled(doc: &Value) -> bool {
    doc["schedules"].as_array().is_some_and(|rules| rules.iter().any(|r| r["enabled"] == true))
}

// Resume drains queued reports before returning. Keep the final revision for
// readback and the calendar step, but only acknowledge the suspended pass.
pub(super) fn resumed_pass(before: &Value, doc: &Value) -> bool {
    let (Some(pass), Some(last)) = (last_run(before), last_run(doc)) else { return false };
    if before["status"] != "paused"
        || !doc["sessionID"].as_str().is_some_and(|s| valid_id(s, 240))
        || before["createdAt"] != doc["createdAt"]
        || pass["status"] != "running"
        || !pass["id"].as_str().is_some_and(|s| valid_id(s, 240))
        || pass["id"] != last["id"]
        || !pass["startedAt"].is_number()
        || pass["startedAt"] != last["startedAt"]
    {
        return false;
    }
    if doc["status"] == "running" {
        return last["status"] == "running";
    }
    // An orphaned shell can be marked failed without ever resuming.
    pass["shell"] != true
        && before["sessionID"] == doc["sessionID"]
        && scheduled(before) == scheduled(doc)
        && last["endedAt"].is_number()
        && matches!(last["status"].as_str(), Some("completed" | "failed"))
        && settled_status(doc, last)
}

fn settled_status(doc: &Value, last: &Value) -> bool {
    if scheduled(doc) { doc["status"] == "idle" } else { doc["status"] == last["status"] }
}

pub(super) fn controlled(opened: &OpenedWorkspace, doc: &Value, receipt: &Value, ack_coordinator: Option<&str>) {
    let mut control = json!({
        "action": receipt["action"],
        "expectedRevision": receipt["expectedRevision"],
        "completedRevision": doc["revision"],
        "pending": 0, "receipts": 0, "unconfirmedReceipts": 0, "partialDescendants": 0,
    });
    if receipt["graceful"] == true {
        control["graceful"] = json!(true);
    }
    if let Some(id) = receipt["requestID"].as_str().filter(|s| valid_id(s, 128)) {
        control["id"] = json!(id);
        control["requestID"] = json!(id);
    }
    remember(
        &CONTROLS,
        opened,
        json!({
            "mission": {
                "id": doc["id"], "projectID": doc["projectID"], "projectCanonical": doc["projectCanonical"],
                "sessionID": doc["sessionID"], "createdAt": doc["createdAt"], "status": doc["status"],
                "pass": pass_identity(doc),
            },
            "ackCoordinator": ack_coordinator,
            "control": control,
        }),
    );
}

pub(in crate::missions) fn control(opened: &OpenedWorkspace, doc: &Value) -> Option<(Value, Option<String>)> {
    let pass = pass_identity(doc).unwrap_or_default();
    let entry = lookup(&CONTROLS, opened, |v| {
        ["id", "sessionID", "createdAt", "status"].iter().all(|&key| v["mission"][key] == doc[key])
            && v["mission"]["pass"] == pass
            && v["control"]["completedRevision"] == doc["revision"]
    })?;
    // Replay addresses the original client target, but only after matching the
    // materialized coordinator above. The panel reads the real session.
    Some((entry["control"].clone(), entry["ackCoordinator"].as_str().map(str::to_owned)))
}
