//! Temporary v2 HTTP compatibility adapter over `missions-v3` RPCs.
//! Keeps `codenomad-client` and `rune-app` working until they switch to native `/missions/v3` routes.
use super::v3_rpc::{OpenedWorkspace, call_rpc, open_workspace, valid_id};
use crate::{Error, Shared, error};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Query, RawQuery, State},
    http::StatusCode as Status,
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
};

const NATIVE_PLAYBOOKS: &str = include_str!("../../contracts/mission-playbooks-native.json");

static RECEIPTS: OnceLock<Mutex<HashMap<(String, String, String), Value>>> = OnceLock::new();

fn receipts() -> &'static Mutex<HashMap<(String, String, String), Value>> {
    RECEIPTS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn ensure_owned(opened: &OpenedWorkspace, doc: &Value) -> Result<(), Error> {
    if !opened.owns_doc(doc) {
        return Err(error(Status::NOT_FOUND, "Mission not found"));
    }
    Ok(())
}

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/missions/playbooks", get(playbooks))
        .route("/api/workspaces/{id}/missions", get(list).post(create))
        .route("/api/workspaces/{id}/missions/calendars", get(calendars_list))
        .route("/api/workspaces/{id}/missions/calendars/{calendar}", put(calendars_save).delete(calendars_delete))
        .route("/api/workspaces/{id}/missions/calendars/{calendar}/{action}", post(calendars_action))
        .route("/api/workspaces/{id}/missions/creation/{request}", get(creation_receipt))
        .route("/api/workspaces/{id}/missions/{mission}/control", post(control))
        .route("/api/workspaces/{id}/missions/{mission}/recover", post(recover))
        .route("/api/workspaces/{id}/missions/{mission}", get(get_mission).patch(update).delete(delete_mission))
        .route("/api/workspaces/{id}/missions/{mission}/admission", get(admission))
        .route("/api/workspaces/{id}/missions/{mission}/content", get(content))
        .route("/api/workspaces/{id}/missions/{mission}/tasks", get(tasks))
        .route("/api/workspaces/{id}/missions/panel-page", post(panel_page).layer(DefaultBodyLimit::max(16 * 1024)))
}

async fn playbooks(RawQuery(raw): RawQuery) -> Result<Response, Error> {
    if let Some(q) = raw.as_deref()
        && !q.is_empty()
        && q != "taskMode=native"
        && q != "taskMode=independent"
    {
        return Err(error(Status::BAD_REQUEST, "Invalid playbook request"));
    }
    Ok(([(axum::http::header::CONTENT_TYPE, "application/json")], NATIVE_PLAYBOOKS).into_response())
}

fn digest43(text: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(text.as_bytes()))
}

fn map_status_and_run_state(v3_status: &str) -> (&'static str, &'static str) {
    match v3_status {
        "draft" => ("active", "prepared"),
        "running" | "idle" => ("active", "running"),
        "paused" => ("active", "paused"),
        "stopped" => ("active", "stopped"),
        "completed" => ("completed", "running"),
        "failed" => ("failed", "running"),
        _ => ("active", "running"),
    }
}

fn map_node_status(v3_status: &str) -> &'static str {
    match v3_status {
        "pending" => "blocked",
        "ready" => "ready",
        "running" => "dispatching",
        "blocked" => "needs-input",
        "completed" => "completed",
        "failed" => "failed",
        "cancelled" => "withdrawn",
        _ => "ready",
    }
}

fn project_summary(doc: &Value) -> Value {
    let (status, run_state) = map_status_and_run_state(doc["status"].as_str().unwrap_or("running"));
    let nodes = doc["nodes"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let excerpt: String = doc["objective"].as_str().unwrap_or_default().chars().take(160).collect();
    json!({
        "id": doc["id"],
        "projectID": doc["projectID"],
        "projectCanonical": doc["projectCanonical"],
        "parentID": doc["parentID"],
        "rootID": doc["rootID"],
        "title": doc["title"],
        "excerpt": excerpt,
        "template": doc["template"],
        "status": status,
        "runState": run_state,
        "taskMode": "native",
        "revision": doc["revision"],
        "createdAt": doc["createdAt"],
        "updatedAt": doc["updatedAt"],
        "taskCount": nodes.len(),
        "coordinatorSessionID": doc["sessionID"],
        "coordinator": { "sessionID": doc["sessionID"] },
    })
}

fn project_task(node: &Value, index: usize) -> Value {
    let status = map_node_status(node["status"].as_str().unwrap_or("ready"));
    let mut row = json!({
        "id": node["id"],
        "key": node["key"],
        "kind": node["kind"],
        "title": node["title"],
        "status": status,
        "blockedBy": node["blockedBy"],
        "order": index as u64,
        "reportCount": if node["summary"].is_string() { 1 } else { 0 },
        "role": node["role"].as_str().unwrap_or("worker"),
        "createdAt": node["createdAt"],
        "updatedAt": node["updatedAt"],
        "dependents": 0,
        "outstandingExecution": status == "dispatching",
        "lateReports": [],
    });
    if let Some(child_id) = node["childMissionID"].as_str() {
        row["childMissionID"] = json!(child_id);
    }
    if let Some(sid) = node["sessionID"].as_str() {
        row["actorSessionID"] = json!(sid);
    }
    row
}

async fn list(State(app): State<Shared>, Path(wid): Path<String>) -> Result<Json<Value>, Error> {
    let (opened, output) = call_rpc(&app, &wid, "list", json!({}), false).await?;
    let missions: Vec<Value> = output["missions"]
        .as_array()
        .map(|items| {
            items.iter().filter(|i| opened.owns_doc(&i["mission"])).map(|i| project_summary(&i["mission"])).collect()
        })
        .unwrap_or_default();
    Ok(Json(json!({
        "available": true,
        "version": 1,
        "projectID": opened.project,
        "missions": missions,
    })))
}

async fn create(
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
    if let Some(sid) = raw["coordinatorSessionId"].as_str().or_else(|| raw["coordinatorSessionID"].as_str()) {
        input["sessionID"] = json!(sid);
    }
    let (opened, doc) = call_rpc(&app, &wid, "create", input, true).await?;
    if !opened.owns_doc(&doc) {
        return Err(error(Status::BAD_GATEWAY, "Mission ownership mismatch"));
    }
    let response = json!({
        "mission": project_summary(&doc),
        "missionID": doc["id"],
        "coordinatorSessionID": doc["sessionID"],
    });
    if let Some(req_id) = raw["requestId"].as_str().filter(|s| valid_id(s, 128)) {
        let mut guard = receipts().lock().unwrap();
        if guard.len() > 256 {
            guard.clear();
        }
        guard.insert((wid, opened.initial, req_id.to_owned()), response.clone());
    }
    Ok(Json(response))
}

async fn creation_receipt(
    State(app): State<Shared>,
    Path((wid, request_id)): Path<(String, String)>,
) -> Result<Json<Value>, Error> {
    if !valid_id(&request_id, 128) {
        return Err(error(Status::BAD_REQUEST, "Invalid creation request ID"));
    }
    let opened = open_workspace(&app, &wid).await?;
    opened.verify_fence(&app, &wid)?;
    let found = receipts().lock().unwrap().get(&(wid, opened.initial.clone(), request_id)).cloned();
    match found {
        Some(value) if opened.owns_doc(&value["mission"]) => Ok(Json(json!({ "status": "created", "result": value }))),
        _ => Err(error(Status::NOT_FOUND, "Creation receipt not found")),
    }
}

async fn get_mission(
    State(app): State<Shared>,
    Path((wid, mission_id)): Path<(String, String)>,
) -> Result<Json<Value>, Error> {
    if !valid_id(&mission_id, 240) {
        return Err(error(Status::BAD_REQUEST, "Invalid Mission ID"));
    }
    let (opened, output) = call_rpc(&app, &wid, "get", json!({ "missionID": mission_id }), false).await?;
    ensure_owned(&opened, &output["mission"])?;
    let tree: Vec<Value> = output["tree"]
        .as_array()
        .map(|docs| docs.iter().filter(|d| opened.owns_doc(d)).cloned().collect())
        .unwrap_or_default();
    Ok(Json(json!({
        "available": true,
        "version": 1,
        "projectID": opened.project,
        "mission": project_summary(&output["mission"]),
        "tree": tree,
        "rollup": output["rollup"],
    })))
}

async fn update(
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
    for key in ["expectedRevision", "title", "objective", "notes", "template", "schedules"] {
        if let Some(v) = obj.get(key) {
            input.insert(key.into(), v.clone());
        }
    }
    if input.len() <= 1 {
        return Err(error(Status::BAD_REQUEST, "Empty Mission update payload"));
    }
    let (opened, doc) = call_rpc(&app, &wid, "update", Value::Object(input), true).await?;
    ensure_owned(&opened, &doc)?;
    Ok(Json(json!({ "mission": project_summary(&doc) })))
}

async fn delete_mission(
    State(app): State<Shared>,
    Path((wid, mission_id)): Path<(String, String)>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, Error> {
    if !valid_id(&mission_id, 240) {
        return Err(error(Status::BAD_REQUEST, "Invalid Mission ID"));
    }
    let delete_sessions = query
        .get("deleteManagedSessions")
        .or_else(|| query.get("deleteSessions"))
        .is_some_and(|v| v == "true" || v == "1");
    let (_opened, out) =
        call_rpc(&app, &wid, "delete", json!({ "missionID": mission_id, "deleteSessions": delete_sessions }), true)
            .await?;
    Ok(Json(json!({ "deleted": true, "affectedIDs": out["affectedIDs"] })))
}

async fn control(
    State(app): State<Shared>,
    Path((wid, mission_id)): Path<(String, String)>,
    Json(raw): Json<Value>,
) -> Result<Json<Value>, Error> {
    if !valid_id(&mission_id, 240) {
        return Err(error(Status::BAD_REQUEST, "Invalid Mission ID"));
    }
    let action = raw["action"]
        .as_str()
        .filter(|a| matches!(*a, "start" | "pause" | "resume" | "stop"))
        .ok_or_else(|| error(Status::BAD_REQUEST, "Invalid Mission control action"))?;
    let (opened, out) =
        call_rpc(&app, &wid, "control", json!({ "missionID": mission_id, "action": action }), true).await?;
    if let Some(mission) = out.get("mission").filter(|v| v.is_object()) {
        ensure_owned(&opened, mission)?;
    }
    Ok(Json(json!({ "ok": true, "affectedIDs": out["affectedIDs"], "mission": out["mission"] })))
}

async fn recover(
    State(app): State<Shared>,
    Path((wid, mission_id)): Path<(String, String)>,
) -> Result<Json<Value>, Error> {
    if !valid_id(&mission_id, 240) {
        return Err(error(Status::BAD_REQUEST, "Invalid Mission ID"));
    }
    let (opened, out) =
        call_rpc(&app, &wid, "control", json!({ "missionID": mission_id, "action": "resume" }), true).await?;
    if let Some(mission) = out.get("mission").filter(|v| v.is_object()) {
        ensure_owned(&opened, mission)?;
    }
    Ok(Json(json!({ "recovered": true, "affectedIDs": out["affectedIDs"] })))
}

async fn admission(
    State(app): State<Shared>,
    Path((wid, mission_id)): Path<(String, String)>,
) -> Result<Json<Value>, Error> {
    if !valid_id(&mission_id, 240) {
        return Err(error(Status::BAD_REQUEST, "Invalid Mission ID"));
    }
    let (opened, out) = call_rpc(&app, &wid, "get", json!({ "missionID": mission_id }), false).await?;
    ensure_owned(&opened, &out["mission"])?;
    Ok(Json(json!({ "available": true, "admitted": true })))
}

async fn content(
    State(app): State<Shared>,
    Path((wid, mission_id)): Path<(String, String)>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, Error> {
    if !valid_id(&mission_id, 240) {
        return Err(error(Status::BAD_REQUEST, "Invalid Mission ID"));
    }
    let (opened, out) = call_rpc(&app, &wid, "get", json!({ "missionID": mission_id }), false).await?;
    let doc = &out["mission"];
    ensure_owned(&opened, doc)?;
    let field = query.get("field").map(String::as_str).unwrap_or("objective");
    let text = match field {
        "notes" => doc["notes"].as_str().unwrap_or_default(),
        "summary" => doc["summary"].as_str().unwrap_or_default(),
        _ => doc["objective"].as_str().unwrap_or_default(),
    };
    Ok(Json(json!({
        "available": true,
        "missionID": mission_id,
        "field": field,
        "text": text,
        "digest": digest43(text),
        "characters": text.encode_utf16().count(),
    })))
}

async fn tasks(
    State(app): State<Shared>,
    Path((wid, mission_id)): Path<(String, String)>,
) -> Result<Json<Value>, Error> {
    if !valid_id(&mission_id, 240) {
        return Err(error(Status::BAD_REQUEST, "Invalid Mission ID"));
    }
    let (opened, out) = call_rpc(&app, &wid, "get", json!({ "missionID": mission_id }), false).await?;
    ensure_owned(&opened, &out["mission"])?;
    let rows: Vec<Value> = out["mission"]["nodes"]
        .as_array()
        .map(|arr| arr.iter().enumerate().map(|(i, n)| project_task(n, i)).collect())
        .unwrap_or_default();
    Ok(Json(json!({
        "available": true,
        "version": 1,
        "projectID": opened.project,
        "missionID": mission_id,
        "tasks": rows,
    })))
}

async fn panel_page(
    State(app): State<Shared>,
    Path(wid): Path<String>,
    Json(req): Json<Value>,
) -> Result<Json<Value>, Error> {
    let source = req["source"].as_str().unwrap_or("summaries");
    let (project, revision, rows): (String, Option<u64>, Vec<String>) = match source {
        "summaries" => {
            let (opened, out) = call_rpc(&app, &wid, "list", json!({}), false).await?;
            let list: Vec<String> = out["missions"]
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .filter(|i| opened.owns_doc(&i["mission"]))
                        .map(|i| project_summary(&i["mission"]).to_string())
                        .collect()
                })
                .unwrap_or_default();
            (opened.project, None, list)
        }
        "mission" | "tasks" => {
            let mission_id = req["missionID"]
                .as_str()
                .filter(|s| valid_id(s, 240))
                .ok_or_else(|| error(Status::BAD_REQUEST, "Missing missionID"))?;
            let (opened, out) = call_rpc(&app, &wid, "get", json!({ "missionID": mission_id }), false).await?;
            let doc = &out["mission"];
            ensure_owned(&opened, doc)?;
            let rev = doc["revision"].as_u64();
            let list = if source == "mission" {
                vec![project_summary(doc).to_string()]
            } else {
                doc["nodes"]
                    .as_array()
                    .map(|arr| arr.iter().enumerate().map(|(i, n)| project_task(n, i).to_string()).collect())
                    .unwrap_or_default()
            };
            (opened.project, rev, list)
        }
        _ => {
            let (opened, _) = call_rpc(&app, &wid, "list", json!({}), false).await?;
            (opened.project, None, Vec::new())
        }
    };
    let joined = rows.join("\n");
    let digest = digest43(&joined);
    let pieces: Vec<Value> = rows
        .iter()
        .enumerate()
        .map(|(index, text)| json!({ "index": index, "offset": 0, "characters": text.encode_utf16().count(), "text": text }))
        .collect();
    Ok(Json(json!({
        "available": true,
        "version": 1,
        "projectID": project,
        "source": source,
        "finishHighWater": Value::Null,
        "discardedEvents": 0,
        "controlUnavailable": false,
        "notificationUnavailable": false,
        "cleanupUnavailable": false,
        "window": { "offset": 0, "end": rows.len(), "total": rows.len(), "order": digest },
        "missionID": req.get("missionID").cloned().unwrap_or(Value::Null),
        "revision": revision,
        "header": Value::Null,
        "field": Value::Null,
        "part": Value::Null,
        "phase": Value::Null,
        "observedAt": Value::Null,
        "taskMarksThrough": Value::Null,
        "page": { "digest": digest, "total": rows.len(), "pieces": pieces, "next": Value::Null },
    })))
}

async fn calendars_list(State(app): State<Shared>, Path(wid): Path<String>) -> Result<Json<Value>, Error> {
    let (opened, out) = call_rpc(&app, &wid, "list", json!({}), false).await?;
    let calendars: Vec<Value> = out["missions"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let doc = &item["mission"];
                    if !opened.owns_doc(doc) {
                        return None;
                    }
                    let schedules = doc["schedules"].as_array()?;
                    if schedules.is_empty() {
                        return None;
                    }
                    Some(json!({
                        "id": doc["id"],
                        "state": if doc["status"] == "paused" { "paused" } else { "active" },
                        "revision": doc["revision"],
                        "mission": {
                            "title": doc["title"],
                            "objective": doc["objective"],
                            "notes": doc["notes"],
                            "template": doc["template"],
                            "coordinatorSessionID": doc["sessionID"],
                        },
                        "schedules": schedules,
                    }))
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Json(json!({ "available": true, "calendars": calendars })))
}

fn build_calendar_save_input(calendar_id: &str, raw: &Value) -> Result<Value, Error> {
    let Some(obj) = raw.as_object() else {
        return Err(error(Status::BAD_REQUEST, "Invalid calendar update payload"));
    };
    let mut input = serde_json::Map::new();
    input.insert("missionID".into(), json!(calendar_id));
    for key in ["title", "objective", "notes", "schedules"] {
        if let Some(v) = obj.get(key).filter(|v| !v.is_null()) {
            input.insert(key.into(), v.clone());
        }
    }
    if input.len() <= 1 {
        return Err(error(Status::BAD_REQUEST, "Empty calendar update payload"));
    }
    Ok(Value::Object(input))
}

async fn calendars_save(
    State(app): State<Shared>,
    Path((wid, calendar_id)): Path<(String, String)>,
    Json(raw): Json<Value>,
) -> Result<Json<Value>, Error> {
    if !valid_id(&calendar_id, 240) {
        return Err(error(Status::BAD_REQUEST, "Invalid calendar ID"));
    }
    let input = build_calendar_save_input(&calendar_id, &raw)?;
    let (opened, doc) = call_rpc(&app, &wid, "update", input, true).await?;
    ensure_owned(&opened, &doc)?;
    Ok(Json(json!({ "calendar": doc })))
}

async fn calendars_delete(
    State(app): State<Shared>,
    Path((wid, calendar_id)): Path<(String, String)>,
) -> Result<Json<Value>, Error> {
    if !valid_id(&calendar_id, 240) {
        return Err(error(Status::BAD_REQUEST, "Invalid calendar ID"));
    }
    let (_opened, out) = call_rpc(&app, &wid, "delete", json!({ "missionID": calendar_id }), true).await?;
    Ok(Json(out))
}

async fn calendars_action(
    State(app): State<Shared>,
    Path((wid, calendar_id, action)): Path<(String, String, String)>,
) -> Result<Json<Value>, Error> {
    if !valid_id(&calendar_id, 240) || !matches!(action.as_str(), "pause" | "resume") {
        return Err(error(Status::BAD_REQUEST, "Invalid calendar action"));
    }
    let (opened, out) =
        call_rpc(&app, &wid, "control", json!({ "missionID": calendar_id, "action": action }), true).await?;
    if let Some(mission) = out.get("mission").filter(|v| v.is_object()) {
        ensure_owned(&opened, mission)?;
    }
    Ok(Json(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendars_save_omits_missing_and_null_fields() {
        let payload = json!({
            "title": "Morning Sync",
            "notes": Value::Null,
        });
        let input = build_calendar_save_input("msn_cal_1", &payload).unwrap();
        let obj = input.as_object().unwrap();
        assert_eq!(obj.get("missionID"), Some(&json!("msn_cal_1")));
        assert_eq!(obj.get("title"), Some(&json!("Morning Sync")));
        assert!(!obj.contains_key("objective"));
        assert!(!obj.contains_key("notes"));
        assert!(!obj.contains_key("schedules"));
    }

    #[test]
    fn calendars_save_rejects_all_null_or_empty_payload() {
        let err = build_calendar_save_input("msn_cal_1", &json!({ "title": Value::Null })).unwrap_err();
        assert_eq!(err.0, Status::BAD_REQUEST);
    }
}
