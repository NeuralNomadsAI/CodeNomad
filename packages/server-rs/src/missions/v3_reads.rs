//! One Mission in one answer, and its long texts one at a time, both from the `document` method of the engine.
use super::{
    v2_compat::{read_document, receipts, task_key, truncate_utf16},
    v2_compat_calendars::project_launch_when,
    v2_compat_content::{report_field, resolve_body, task_results},
    v3_routes::summary,
};
use crate::{Error, Shared, error};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode as Status,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};

/// The Mission, its plan and the results of its steps. `texts` names what `text` can answer, with its length in
/// UTF-16 units.
pub(super) async fn map(
    State(app): State<Shared>,
    Path((wid, mission)): Path<(String, String)>,
) -> Result<Json<Value>, Error> {
    let (opened, doc) = read_document(&app, &wid, &mission, json!({ "panel": true })).await?;
    let mut mission = project(&doc);
    // The last action, while it is what gave this revision: it settles a request whose answer was lost.
    let control = receipts::control(&opened, &doc).map(|(receipt, _)| receipt);
    mission["control"] = json!(control.filter(|receipt| receipt["requestID"].is_string()));
    Ok(Json(json!({ "projectID": opened.project, "directory": opened.dir, "mission": mission })))
}

#[derive(Deserialize)]
pub(super) struct Wanted {
    field: String,
    step: Option<String>,
    result: Option<String>,
}

/// A whole text: of the Mission, of a step or of a result. Evidence, next steps and artifacts keep their JSON form.
pub(super) async fn text(
    State(app): State<Shared>,
    Path((wid, mission)): Path<(String, String)>,
    Query(wanted): Query<Wanted>,
) -> Result<Json<Value>, Error> {
    let step = wanted.step.as_deref().map(task_key);
    let kind = match (&step, &wanted.result) {
        (None, None) => "mission",
        (Some(_), None) => "task",
        (None, Some(_)) => "report",
        _ => return Err(error(Status::BAD_REQUEST, "Ask for a step or a result, not both")),
    };
    let mut input = json!({ "panel": true });
    if let Some(step) = &step {
        input["briefKey"] = json!(step);
    }
    let (_, doc) = read_document(&app, &wid, &mission, input).await?;
    let (text, structured) = resolve_body(&doc, kind, &wanted.field, step.as_deref(), wanted.result.as_deref())
        .ok_or_else(|| error(Status::NOT_FOUND, "Mission text not found"))?;
    let content = if structured { serde_json::from_str(&text).unwrap_or_default() } else { json!(text) };
    Ok(Json(json!({ "revision": doc["revision"], "content": content })))
}

fn project(doc: &Value) -> Value {
    let list = |field: &str| doc[field].as_array().map(Vec::as_slice).unwrap_or_default();
    let mut mission = summary(doc);
    copy(
        doc,
        &mut mission,
        &[
            "template",
            "profiles",
            "profileChoices",
            "coordinatorDedicated",
            "coordinatorSyncPending",
            "schedules",
            "autonomy",
            "stopPending",
            "gracefulPause",
            "createdAt",
            "projectCanonical",
        ],
    );
    mission["scheduled"] = json!(!list("schedules").is_empty());
    if !list("schedules").is_empty() {
        // The schedule as the form edits it. Null when the form cannot show it.
        mission["launch"] = json!({ "when": project_launch_when(list("schedules"), doc["projectCanonical"].as_str()) });
    }
    mission["steps"] = json!(list("nodes").len());
    mission["texts"] = texts(["objective", "notes", "summary"].map(|field| (field, doc[field].as_str().map(units))));
    mission["plan"] = list("nodes").iter().map(|node| step(doc, node)).collect();
    mission
}

fn step(doc: &Value, node: &Value) -> Value {
    let mut step = json!({});
    copy(
        node,
        &mut step,
        &[
            "id",
            "key",
            "kind",
            "title",
            "role",
            "status",
            "verdict",
            "stage",
            "round",
            "blockedBy",
            "sessionID",
            "childMissionID",
            "createdAt",
            "updatedAt",
        ],
    );
    step["texts"] = texts([("brief", node["brief"].as_str().map(units))]);
    step["results"] = task_results(doc, node["key"].as_str().unwrap_or_default())
        .iter()
        .map(|result| {
            let mut row = json!({ "excerpt": truncate_utf16(result["summary"].as_str().unwrap_or_default(), 482) });
            copy(result, &mut row, &["id", "sessionID", "outcome", "late", "createdAt"]);
            row["texts"] = texts(["summary", "evidence", "next", "artifact"].map(|field| {
                let text = report_field(result, field).filter(|(text, _)| text != "[]");
                (field, text.map(|(text, _)| units(&text)))
            }));
            row
        })
        .collect();
    step
}

fn copy(from: &Value, to: &mut Value, fields: &[&str]) {
    for field in fields {
        if let Some(value) = from.get(field) {
            to[*field] = value.clone();
        }
    }
}

fn units(text: &str) -> u64 {
    text.encode_utf16().count() as u64
}

fn texts<const N: usize>(lengths: [(&str, Option<u64>); N]) -> Value {
    let present = lengths.into_iter().filter_map(|(field, length)| Some((field, length.filter(|n| *n > 0)?)));
    Value::Object(present.map(|(field, length)| (field.to_owned(), json!(length))).collect::<Map<_, _>>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_map_names_every_text_without_carrying_it() {
        let long = "x".repeat(5000);
        let doc = json!({
            "id": "msn_1", "title": "T", "objective": long, "notes": "", "status": "running", "sessionID": "ses_1",
            "revision": 3, "updatedAt": 9, "createdAt": 1, "template": "custom", "runs": [{ "status": "running" }],
            "schedules": [{ "id": "sch_0", "name": "Schedule 1", "kind": "mission", "enabled": true,
                "trigger": { "type": "cron", "cron": "0 8 * * *", "tz": "Europe/Paris" } }],
            "nodes": [
                { "id": "a", "key": "a", "kind": "task", "title": "A", "brief": long, "status": "completed",
                  "summary": long, "createdAt": 1, "updatedAt": 5, "blockedBy": [] },
                { "id": "b", "key": "b", "kind": "task", "title": "B", "brief": "", "status": "ready",
                  "createdAt": 1, "updatedAt": 1, "blockedBy": ["a"] },
            ],
            "reports": [{ "id": "att_1", "nodeKey": "a", "sessionID": "ses_2", "outcome": "completed",
                "summary": long, "evidence": ["seen"], "next": [], "createdAt": 5 }],
        });
        let mission = project(&doc);
        assert!(mission.to_string().len() < 3000, "{mission}");
        assert_eq!((&mission["steps"], &mission["scheduled"]), (&json!(2), &json!(true)));
        assert_eq!(mission["launch"]["when"][0]["expression"], "0 8 * * *");
        assert_eq!(mission["texts"], json!({ "objective": 5000 }));
        assert_eq!(mission["plan"][0]["texts"], json!({ "brief": 5000 }));
        assert_eq!(mission["plan"][1]["texts"], json!({}));
        let results = mission["plan"][0]["results"].as_array().unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0]["sessionID"], "ses_2");
        assert_eq!(results[0]["texts"], json!({ "summary": 5000, "evidence": 8 }));
        let named = resolve_body(&doc, "report", "evidence", None, results[0]["id"].as_str());
        assert_eq!(named, Some((r#"["seen"]"#.into(), true)));
    }
}
