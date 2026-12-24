//! Answers of the Mission `map` read for tests.
use serde_json::{Value, json};

fn merged(mut base: Value, changes: Value) -> Value {
    for (field, value) in changes.as_object().expect("an object of changes") {
        base[field] = value.clone();
    }
    base
}

/// A step of the plan, as the engine stores it (`running`, `pending`, `blocked`…).
pub(crate) fn step(key: &str, status: &str, changes: Value) -> Value {
    merged(
        json!({
            "id": key, "key": key, "kind": "task", "title": key, "role": "developer",
            "status": status, "blockedBy": [], "createdAt": 1, "updatedAt": 2,
            "texts": {}, "results": [],
        }),
        changes,
    )
}

/// The `missions/v3/{id}/map` answer for a running Mission whose conversation is `ses_coord`.
pub(crate) fn answer(
    project: &str,
    id: &str,
    revision: u64,
    changes: Value,
    plan: Value,
) -> String {
    let mission = json!({
        "id": id, "parentID": null, "title": id, "excerpt": "Objective", "status": "running",
        "scheduled": false, "open": true, "lastOutcome": null, "sessionID": "ses_coord",
        "revision": revision, "updatedAt": 1, "template": "custom",
        "projectCanonical": "/repo", "texts": {}, "schedules": [], "control": null, "plan": plan,
    });
    json!({"projectID": project, "directory": "/repo", "mission": merged(mission, changes)})
        .to_string()
}
