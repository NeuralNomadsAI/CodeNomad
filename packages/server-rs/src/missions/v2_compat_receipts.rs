//! Bounded HTTP readback for the current workspace occurrence. Mutations publish
//! their receipts before releasing the server's Mission control slot.
use super::{OpenedWorkspace, valid_id};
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

pub(super) fn controlled(opened: &OpenedWorkspace, doc: &Value, receipt: &Value, ack_coordinator: Option<&str>) {
    // Pausing a paused Mission changes nothing: the receipt that gave this revision stays.
    if doc["revision"].as_u64() <= receipt["expectedRevision"].as_u64() {
        return;
    }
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
            "mission": { "id": doc["id"], "projectID": doc["projectID"], "projectCanonical": doc["projectCanonical"] },
            "ackCoordinator": ack_coordinator,
            "control": control,
        }),
    );
}

pub(in crate::missions) fn control(opened: &OpenedWorkspace, doc: &Value) -> Option<(Value, Option<String>)> {
    // Every change of status, pass or coordinator raises the revision.
    let entry = lookup(&CONTROLS, opened, |v| {
        v["mission"]["id"] == doc["id"] && v["control"]["completedRevision"] == doc["revision"]
    })?;
    // Replay addresses the original client target. The panel reads the real session.
    Some((entry["control"].clone(), entry["ackCoordinator"].as_str().map(str::to_owned)))
}
