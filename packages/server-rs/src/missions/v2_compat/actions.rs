//! One-time Mission mutations, creation receipts, lifecycle control, recovery, admission, and body slices.
//! Active consumers: `crates/codenomad-client/src/missions/{one_time,lifecycle,recovery,briefing,content}.rs`
//! and `packages/rune-app/src/missions/`.
use super::super::v2_compat_calendars::calendar_view_id;
use super::super::v2_compat_content::build_content_response;
use super::super::v3_rpc::{OpenedWorkspace, acquire_slot, call_opened_rpc, call_rpc, open_workspace, valid_id};
use super::calendar_schedules::{CalendarSchedulesUpdate, extract_calendar_schedules};
use super::calendars::calendar_invalid_input;
use super::projection::{coordinator_session_id, project_created_mission, project_summary};
use super::{
    JS_MAX, conflict, document_revision, ensure_affected, ensure_owned, expected_revision, read_document, read_target,
    receipts, request_id, utf16_digest,
};
use crate::{App, Error, Shared, error};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode as Status,
};
use serde_json::{Value, json};
use std::collections::HashMap;

pub(super) async fn create(
    State(app): State<Shared>,
    Path(wid): Path<String>,
    Json(raw): Json<Value>,
) -> Result<Json<Value>, Error> {
    let objective = raw["objective"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| error(Status::BAD_REQUEST, "Mission objective is required"))?;
    let title = raw["title"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| objective.chars().take(80).collect());
    let mut input = json!({
        "title": title,
        "objective": objective,
        "template": raw["template"].as_str().unwrap_or("custom"),
        "start": raw.get("start").and_then(Value::as_bool).unwrap_or(false),
    });
    if let Some(notes) = raw["notes"].as_str() {
        input["notes"] = json!(notes);
    }
    if let Some(parent_id) = raw["parentID"].as_str() {
        input["parentID"] = json!(parent_id);
    }
    if let Some(profiles) = raw.get("profiles").filter(|v| v.is_object()) {
        input["profiles"] = profiles.clone();
    }
    if let Some(sid) = raw["coordinatorSessionId"].as_str().or_else(|| raw["coordinatorSessionID"].as_str()) {
        input["sessionID"] = json!(sid);
    }
    let request_id = raw.get("requestId").map(|_| request_id(&raw)).transpose()?;
    let digest = utf16_digest(&raw.to_string());
    let _slot = acquire_slot(&app.mission_control_slot).await?;
    let opened = open_workspace(&app, &wid).await?;
    opened.verify_fence(&app, &wid)?;
    if let Some(id) = request_id
        && let Some((response, prior)) = receipts::creation(&opened, id)
    {
        if digest != prior {
            return Err(conflict("request-conflict"));
        }
        return Ok(Json(response));
    }
    let doc = call_opened_rpc(&app, &wid, &opened, "create", input, true).await?;
    if !opened.owns_doc(&doc) {
        return Err(error(Status::BAD_GATEWAY, "Mission ownership mismatch"));
    }
    let response = build_create_response(&doc, &opened.project, &opened.canonical, &opened.dir);
    if let Some(id) = request_id {
        receipts::created(&opened, id, &digest, response.clone());
    }
    Ok(Json(response))
}

pub(super) fn build_create_response(doc: &Value, project: &str, canonical: &str, dir: &str) -> Value {
    let coord_sid = coordinator_session_id(doc);
    json!({
        "mission": project_created_mission(doc, project, canonical, dir),
        "missionID": doc["id"],
        "coordinatorSessionId": coord_sid,
        "acknowledgement": "fresh",
    })
}

pub(super) async fn creation_receipt(
    State(app): State<Shared>,
    Path((wid, request_id)): Path<(String, String)>,
) -> Result<Json<Value>, Error> {
    if !valid_id(&request_id, 128) {
        return Err(error(Status::BAD_REQUEST, "Invalid creation request ID"));
    }
    let opened = open_workspace(&app, &wid).await?;
    opened.verify_fence(&app, &wid)?;
    receipts::creation(&opened, &request_id)
        .map(|(value, _)| Json(value))
        .ok_or_else(|| error(Status::NOT_FOUND, "Creation receipt not found"))
}

pub(super) async fn update(
    State(app): State<Shared>,
    Path((wid, mission_id)): Path<(String, String)>,
    Json(raw): Json<Value>,
) -> Result<Json<Value>, Error> {
    if !valid_id(&mission_id, 240) {
        return Err(error(Status::BAD_REQUEST, "Invalid Mission ID"));
    }
    let Some(obj) = raw.as_object() else {
        return Err(error(Status::BAD_REQUEST, "Invalid Mission update payload"));
    };
    let mut input = serde_json::Map::new();
    input.insert("missionID".into(), json!(mission_id));
    for key in [
        "expectedRevision",
        "parentID",
        "title",
        "objective",
        "notes",
        "template",
        "schedules",
        "profiles",
        "scheduleEnabled",
    ] {
        if let Some(v) = obj.get(key) {
            input.insert(key.into(), v.clone());
        }
    }
    let mut snapshot = None;
    if let Some(launch) = obj.get("launch") {
        if launch.is_null() {
            input.insert("schedules".into(), json!([]));
        } else {
            let (opened, doc) = read_target(&app, &wid, &mission_id).await?;
            snapshot = Some((opened, document_revision(&doc)?));
            match extract_calendar_schedules(&raw, &raw, calendar_view_id(&doc), Some(&doc))? {
                CalendarSchedulesUpdate::Replace(schedules) => {
                    input.insert("schedules".into(), schedules);
                }
                CalendarSchedulesUpdate::Unchanged => {}
                CalendarSchedulesUpdate::None => return Err(calendar_invalid_input("Invalid launch criteria")),
            }
        }
    }
    if input.len() <= 1 {
        return Err(error(Status::BAD_REQUEST, "Empty Mission update payload"));
    }
    input.insert("compact".into(), json!(true));
    let (opened, doc) = if let Some((opened, revision)) = snapshot {
        input.entry("expectedRevision").or_insert(json!(revision));
        let _slot = acquire_slot(&app.mission_control_slot).await?;
        let doc = call_opened_rpc(&app, &wid, &opened, "update", Value::Object(input), true).await?;
        (opened, doc)
    } else {
        call_rpc(&app, &wid, "update", Value::Object(input), true).await?
    };
    ensure_owned(&opened, &doc)?;
    Ok(Json(json!({ "mission": project_summary(&doc) })))
}

pub(super) async fn delete_mission(
    State(app): State<Shared>,
    Path((wid, mission_id)): Path<(String, String)>,
    Json(raw): Json<Value>,
) -> Result<Json<Value>, Error> {
    request_id(&raw)?;
    let expected = expected_revision(&raw)?;
    let managed = raw["deleteManagedSessions"]
        .as_bool()
        .ok_or_else(|| error(Status::BAD_REQUEST, "Invalid Mission deletion options"))?;
    let _slot = acquire_slot(&app.mission_control_slot).await?;
    let (opened, doc) = read_target(&app, &wid, &mission_id).await?;
    if doc["revision"] != expected {
        return Err(conflict("revision-conflict"));
    }
    let input = json!({
        "missionID": mission_id, "expectedRevision": expected,
        "deleteManagedSessions": managed, "deleteSessions": false,
    });
    let out = call_opened_rpc(&app, &wid, &opened, "delete", input, true).await?;
    ensure_affected(&out, &mission_id)?;
    Ok(Json(json!({ "deleted": true, "affectedIDs": out["affectedIDs"] })))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_control_response(
    doc: &Value,
    project: &str,
    canonical: &str,
    dir: &str,
    mission_id: &str,
    action: &str,
    request_id: Option<&str>,
    expected_revision: Option<u64>,
    graceful: Option<bool>,
    ack_coordinator: Option<&str>,
    affected_ids: &Value,
) -> Value {
    let mut mission = project_created_mission(doc, project, canonical, dir);
    if let (Some(coord), Some(obj)) = (ack_coordinator, mission.as_object_mut()) {
        obj.insert("coordinatorSessionId".into(), json!(coord));
        obj.insert(
            "actors".into(),
            json!([{
                "kind": "coordinator",
                "sessionId": coord,
                "location": { "directory": dir },
            }]),
        );
    }
    let revision = doc["revision"].as_u64().unwrap_or(1).min(JS_MAX);
    let mut receipt = json!({
        "missionID": mission_id,
        "action": action,
        "pending": [],
        "unconfirmedReceipts": 0,
        "receipts": [],
        "completedRevision": revision,
    });
    if let Some(req_id) = request_id {
        receipt["requestID"] = json!(req_id);
    }
    if let Some(exp) = expected_revision {
        receipt["expectedRevision"] = json!(exp.min(JS_MAX));
    }
    if graceful == Some(true) {
        receipt["graceful"] = json!(true);
    }
    if let Some(obj) = mission.as_object_mut() {
        obj.insert("control".into(), receipt);
    }
    json!({
        "ok": true,
        "affectedIDs": affected_ids,
        "mission": mission,
    })
}

pub(super) async fn dispatch_control(
    app: &App,
    wid: &str,
    opened: &OpenedWorkspace,
    before: &Value,
    action: &str,
    graceful: bool,
) -> Result<Value, Error> {
    let revision = document_revision(before)?;
    let id = before["id"].as_str().ok_or_else(|| error(Status::BAD_GATEWAY, "Invalid Mission ID"))?;
    let mut input = json!({ "missionID": id, "action": action, "expectedRevision": revision, "compact": true });
    if graceful {
        input["graceful"] = json!(true);
    }
    let out = call_opened_rpc(app, wid, opened, "control", input, true).await?;
    ensure_affected(&out, id)?;
    let doc = &out["mission"];
    ensure_owned(opened, doc)?;
    let applied = match action {
        "pause" => doc["status"] == "paused",
        "stop" => doc["status"] == "stopped",
        "start" => receipts::started_pass(before, doc),
        "resume" => receipts::resumed_pass(before, doc),
        _ => false,
    };
    if !applied
        || doc["id"] != id
        // One stopped before its conversation was created has none.
        || before["sessionID"].is_string() && doc["sessionID"].is_string() && doc["sessionID"] != before["sessionID"]
        || !doc["revision"].as_u64().is_some_and(|r| r > revision && r <= JS_MAX)
    {
        return Err(error(Status::BAD_GATEWAY, "Mission control unconfirmed"));
    }
    Ok(out)
}

pub(super) async fn control(
    State(app): State<Shared>,
    Path((wid, mission_id)): Path<(String, String)>,
    Json(raw): Json<Value>,
) -> Result<Json<Value>, Error> {
    let action = raw["action"]
        .as_str()
        .filter(|a| matches!(*a, "start" | "pause" | "resume" | "stop"))
        .ok_or_else(|| error(Status::BAD_REQUEST, "Invalid Mission control action"))?;
    let request_id = request_id(&raw)?;
    let expected = expected_revision(&raw)?;
    let graceful = raw.get("graceful").is_some();
    if graceful && (raw["graceful"] != true || action != "pause") {
        return Err(error(Status::BAD_REQUEST, "Invalid Mission pause options"));
    }
    let _slot = acquire_slot(&app.mission_control_slot).await?;
    let (opened, before_doc) = read_target(&app, &wid, &mission_id).await?;
    let has_schedules = before_doc["schedules"].as_array().is_some_and(|arr| !arr.is_empty());
    let has_running_run = before_doc["runs"]
        .as_array()
        .is_some_and(|runs| runs.iter().any(|run| run["status"].as_str() == Some("running")));
    let (out, ack_coordinator) = if before_doc["revision"] != expected {
        // The client pauses a calendar before pausing its running Mission. Only
        // acknowledge the exact transition we witnessed, never an arbitrary later pause.
        let (prior, target) = receipts::control(&opened, &before_doc).ok_or_else(|| conflict("revision-conflict"))?;
        if prior["expectedRevision"] != expected
            || prior["action"] != action
            || (prior["graceful"] == true) != graceful
            || !(prior["requestID"] == request_id || prior["requestID"].is_null() && has_schedules && graceful)
        {
            return Err(conflict("revision-conflict"));
        }
        (json!({"mission": before_doc, "affectedIDs": [mission_id]}), target)
    } else {
        let rpc_action = if action == "start" && before_doc["status"] == "paused" && (!has_schedules || has_running_run)
        {
            "resume"
        } else {
            action
        };
        let out = dispatch_control(&app, &wid, &opened, &before_doc, rpc_action, graceful).await?;
        // The caller knows the coordinator it saw, which can appear or go with this change.
        let changed = before_doc["sessionID"].is_null() || out["mission"]["sessionID"].is_null();
        (out, changed.then(|| coordinator_session_id(&before_doc)))
    };
    let response = build_control_response(
        &out["mission"],
        &opened.project,
        &opened.canonical,
        &opened.dir,
        &mission_id,
        action,
        Some(request_id),
        Some(expected),
        graceful.then_some(true),
        ack_coordinator.as_deref(),
        &out["affectedIDs"],
    );
    if action != "resume" {
        receipts::controlled(&opened, &out["mission"], &response["mission"]["control"], ack_coordinator.as_deref());
    }
    Ok(Json(response))
}

pub(super) async fn recover(
    State(app): State<Shared>,
    Path((wid, mission_id)): Path<(String, String)>,
    Json(raw): Json<Value>,
) -> Result<Json<Value>, Error> {
    let expected = expected_revision(&raw)?;
    if raw["target"] != "coordinator" || raw.get("taskKey").is_some() {
        return Err(conflict("recovery-conflict"));
    }
    let _slot = acquire_slot(&app.mission_control_slot).await?;
    let (opened, doc) = read_target(&app, &wid, &mission_id).await?;
    if doc["revision"] != expected {
        return Err(conflict("revision-conflict"));
    }
    if doc["status"] != "failed" || !doc["sessionID"].as_str().is_some_and(|s| valid_id(s, 240)) {
        return Err(conflict("recovery-conflict"));
    }
    let out = dispatch_control(&app, &wid, &opened, &doc, "start", false).await?;
    let mission = project_created_mission(&out["mission"], &opened.project, &opened.canonical, &opened.dir);
    Ok(Json(json!({ "admitted": true, "mission": mission, "affectedIDs": out["affectedIDs"] })))
}

pub(super) async fn admission(
    State(app): State<Shared>,
    Path((wid, mission_id)): Path<(String, String)>,
) -> Result<Json<Value>, Error> {
    let (opened, doc) = read_target(&app, &wid, &mission_id).await?;
    if doc["status"] != "running" || !doc["sessionID"].as_str().is_some_and(|s| valid_id(s, 240)) {
        return Err(conflict("mission-not-running"));
    }
    let mission = project_created_mission(&doc, &opened.project, &opened.canonical, &opened.dir);
    Ok(Json(json!({ "available": true, "admitted": true, "mission": mission })))
}

pub(super) async fn content(
    State(app): State<Shared>,
    Path((wid, mission_id)): Path<(String, String)>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, Error> {
    if !valid_id(&mission_id, 240) {
        return Err(error(Status::BAD_REQUEST, "Invalid Mission ID"));
    }
    if query.get("offset").is_some_and(|raw| raw.parse::<u64>().is_err()) {
        return Err(error(Status::BAD_REQUEST, "Invalid content offset"));
    }
    let mut input = json!({"panel":true});
    if query.get("kind").is_some_and(|kind| kind == "task")
        && query.get("field").is_some_and(|field| field == "brief")
        && let Some(key) = query.get("taskKey")
    {
        input["briefKey"] = json!(key);
    }
    match read_document(&app, &wid, &mission_id, input).await {
        Ok((opened, doc)) => Ok(Json(build_content_response(&opened.project, &mission_id, &doc, &query))),
        Err((Status::NOT_FOUND, _)) => {
            let opened = open_workspace(&app, &wid).await?;
            opened.verify_fence(&app, &wid)?;
            Ok(Json(json!({
                "available": true,
                "version": 1,
                "projectID": opened.project,
                "missionID": mission_id,
                "refused": "mission-not-found",
            })))
        }
        Err(err) => Err(err),
    }
}
