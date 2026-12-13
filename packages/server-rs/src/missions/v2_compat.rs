//! Temporary v2 HTTP compatibility adapter over `missions-v3` RPCs.
//! Keeps `codenomad-client` and `rune-app` working until they switch to native `/missions/v3` routes.
use super::inventory;
use super::v2_compat_calendars::{
    CAL_ID_PREFIX, calendar_view_id, canonical_schedule_content_key, fetch_live_automations, project_calendar_view,
    project_launch_when, schedules_equal,
};
use super::v2_compat_content::build_content_response;
use super::v3_rpc::{OpenedWorkspace, call_rpc, open_workspace, valid_id};
use crate::{App, Error, Shared, error};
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
    collections::{HashMap, HashSet},
    sync::{Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

/// Generated from the engine's playbooks.json by `packages/opencode-plugins/scripts/export-mission-playbooks.ts`.
pub(super) const NATIVE_PLAYBOOKS: &str = include_str!("../../contracts/mission-playbooks-native.json");
const PANEL_PAGE_LIMIT: usize = 50;
/// Piece text per panel-page response; with envelope and piece metadata this stays under 64 KiB.
const PAGE_SLICE_BYTES: usize = 48 * 1024;
const ACTOR_PAGE_LIMIT: usize = 160;
pub(super) const JS_MAX: u64 = (1 << 53) - 1;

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
        .route("/api/workspaces/{id}/missions/calendars", get(calendars_list).post(calendars_create))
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

pub(super) fn truncate_utf16(text: &str, max_units: usize) -> String {
    let mut out = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let len = ch.len_utf16();
        if used + len > max_units {
            break;
        }
        used += len;
        out.push(ch);
    }
    out
}

pub(super) fn utf16_digest(text: &str) -> String {
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 2048];
    let mut written = 0;
    for unit in text.encode_utf16() {
        buffer[written..written + 2].copy_from_slice(&unit.to_le_bytes());
        written += 2;
        if written == buffer.len() {
            hash.update(buffer);
            written = 0;
        }
    }
    hash.update(&buffer[..written]);
    URL_SAFE_NO_PAD.encode(hash.finalize())
}

fn rows_digest(rows: &[String]) -> String {
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 2048];
    hash.update([b'[', 0]);
    for (index, row) in rows.iter().enumerate() {
        if index != 0 {
            hash.update([b',', 0]);
        }
        let mut written = 0;
        for unit in row.encode_utf16() {
            buffer[written..written + 2].copy_from_slice(&unit.to_le_bytes());
            written += 2;
            if written == buffer.len() {
                hash.update(buffer);
                written = 0;
            }
        }
        hash.update(&buffer[..written]);
    }
    hash.update([b']', 0]);
    URL_SAFE_NO_PAD.encode(hash.finalize())
}

fn between_runs_status_and_run_state(doc: &Value) -> (&'static str, &'static str) {
    let last_run = doc["runs"]
        .as_array()
        .and_then(|runs| runs.iter().rev().find(|run| run["status"].as_str() != Some("skipped")));
    match last_run {
        Some(last) if last["status"].as_str() == Some("failed") => ("failed", "running"),
        Some(last) if last["status"].as_str() == Some("stopped") => ("stopped", "running"),
        Some(_) => ("completed", "running"),
        None => ("active", "prepared"),
    }
}

fn map_status_and_run_state(doc: &Value) -> (&'static str, &'static str) {
    match doc["status"].as_str().unwrap_or("running") {
        "draft" => ("active", "prepared"),
        "running" => ("active", "running"),
        "idle" => between_runs_status_and_run_state(doc),
        "paused" => {
            let has_schedules = doc["scheduled"] == true || doc["schedules"].as_array().is_some_and(|arr| !arr.is_empty());
            let has_running_run = doc["runs"]
                .as_array()
                .is_some_and(|runs| runs.iter().any(|run| run["status"].as_str() == Some("running")));
            if has_schedules && !has_running_run {
                between_runs_status_and_run_state(doc)
            } else {
                ("active", "paused")
            }
        }
        "stopped" => ("stopped", "stopped"),
        "completed" => ("completed", "running"),
        "failed" => ("failed", "running"),
        _ => ("active", "running"),
    }
}

pub(super) fn map_node_status(v3_status: &str) -> &'static str {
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

pub(super) fn normalize_template(raw: Option<&str>) -> &'static str {
    match raw.unwrap_or("custom") {
        "debug" => "debug",
        "wayfinder" => "wayfinder",
        "delivery" => "delivery",
        "compare" => "compare",
        _ => "custom",
    }
}

fn coordinator_session_id(doc: &Value) -> String {
    if let Some(sid) = doc["sessionID"].as_str().filter(|s| valid_id(s, 240)) {
        return sid.to_owned();
    }
    let id = doc["id"].as_str().filter(|s| !s.is_empty()).unwrap_or("draft");
    truncate_utf16(&format!("pending:{id}"), 240)
}

fn actor_count(doc: &Value) -> u64 {
    let mut seen: HashSet<&str> = HashSet::new();
    if let Some(sid) = doc["sessionID"].as_str().filter(|s| valid_id(s, 240)) {
        seen.insert(sid);
    }
    if let Some(nodes) = doc["nodes"].as_array() {
        for node in nodes {
            if let Some(sid) = node["sessionID"].as_str().filter(|s| valid_id(s, 240)) {
                seen.insert(sid);
            }
        }
    }
    seen.len() as u64
}

fn project_summary(doc: &Value) -> Value {
    let (status, run_state) = map_status_and_run_state(doc);
    let nodes = doc["nodes"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let title = doc["title"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(|s| truncate_utf16(s, 60));
    let objective = truncate_utf16(doc["objective"].as_str().unwrap_or_default(), 1004);
    let updated_at = doc["updatedAt"].as_f64().filter(|v| v.is_finite()).unwrap_or(0.0);
    let revision = doc["revision"].as_u64().unwrap_or(1).min(JS_MAX);
    let mut map = serde_json::Map::new();
    map.insert("id".into(), json!(doc["id"].as_str().unwrap_or_default()));
    if let Some(parent_id) = doc["parentID"].as_str().filter(|s| valid_id(s, 240)) {
        map.insert("parentID".into(), json!(parent_id));
    }
    if let Some(root_id) = doc["rootID"].as_str().filter(|s| valid_id(s, 240)) {
        map.insert("rootID".into(), json!(root_id));
    }
    map.insert("title".into(), title.map_or(Value::Null, Value::String));
    map.insert("objective".into(), Value::String(objective));
    map.insert("status".into(), json!(status));
    map.insert("runState".into(), json!(run_state));
    map.insert("coordinatorSessionId".into(), json!(coordinator_session_id(doc)));
    map.insert("actorCount".into(), json!(doc["actorCount"].as_u64().unwrap_or_else(|| actor_count(doc))));
    map.insert("updatedAt".into(), json!(updated_at));
    map.insert("revision".into(), json!(revision));
    map.insert("finishSequence".into(), Value::Null);
    map.insert("taskCount".into(), json!(doc["taskCount"].as_u64().unwrap_or(nodes.len() as u64)));
    Value::Object(map)
}

fn project_created_mission(doc: &Value, project: &str, canonical: &str, dir: &str) -> Value {
    let coord_sid = coordinator_session_id(doc);
    let raw_canonical = doc["projectCanonical"].as_str().filter(|s| !s.is_empty()).unwrap_or(canonical);
    let project_canonical =
        if raw_canonical.is_empty() { "/".to_owned() } else { truncate_utf16(raw_canonical, 20_000) };
    let mut mission = project_summary(doc);
    if let Some(obj) = mission.as_object_mut() {
        obj.insert("projectID".into(), json!(project));
        obj.insert("projectCanonical".into(), json!(project_canonical));
        obj.insert(
            "actors".into(),
            json!([{
                "kind": "coordinator",
                "sessionId": coord_sid,
                "location": { "directory": dir },
            }]),
        );
    }
    mission
}

fn body_descriptor(text: &str) -> Value {
    json!({
        "characters": text.encode_utf16().count() as u64,
        "digest": utf16_digest(text),
    })
}

fn project_task_with_context(
    node: &Value,
    index: usize,
    dependents: u64,
    coord_sid: &str,
    reports: &mut Vec<Value>,
    recorded: &[&Value],
) -> (Value, &'static str) {
    let status = map_node_status(node["status"].as_str().unwrap_or("ready"));
    let id =
        node["id"].as_str().filter(|s| valid_id(s, 240)).map(str::to_owned).unwrap_or_else(|| format!("node-{index}"));
    let key =
        node["key"].as_str().filter(|s| valid_id(s, 64)).map(str::to_owned).unwrap_or_else(|| truncate_utf16(&id, 64));
    let title = truncate_utf16(node["title"].as_str().filter(|s| !s.is_empty()).unwrap_or(&key), 240);
    let blocked_by: Vec<Value> = node["blockedBy"]
        .as_array()
        .map(|arr| {
            arr.iter().filter_map(|v| v.as_str().filter(|s| valid_id(s, 240)).map(|s| json!(s))).take(24).collect()
        })
        .unwrap_or_default();
    let role = node["role"].as_str().filter(|s| valid_id(s, 240)).unwrap_or("worker");
    let created_at = node["createdAt"].as_u64().unwrap_or(0).min(JS_MAX);
    let updated_at = node["updatedAt"].as_u64().unwrap_or(created_at).min(JS_MAX);
    let mut bodies = serde_json::Map::new();
    if let Some(brief) = node["brief"].as_str().filter(|s| !s.is_empty()) {
        bodies.insert("brief".into(), body_descriptor(brief));
    }
    let first = reports.len();
    for rep in recorded {
        let summary = rep["summary"].as_str().unwrap_or_default();
        let mut fields = serde_json::Map::new();
        for field in ["summary", "evidence", "next", "artifact"] {
            if let Some((text, _)) = super::v2_compat_content::report_field(rep, field) {
                fields.insert(field.into(), body_descriptor(&text));
            }
        }
        let mut projected = json!({
            "id": rep["id"],
            "taskKey": key,
            "sessionId": rep["sessionID"].as_str().filter(|s| valid_id(s, 240)).unwrap_or(coord_sid),
            "outcome": rep["outcome"],
            "createdAt": rep["createdAt"].as_u64().unwrap_or(updated_at).min(JS_MAX),
            "excerpt": truncate_utf16(summary, 482),
            "bodies": fields,
        });
        if super::v2_compat_content::report_is_late(rep, Some(node)) {
            projected["late"] = json!(true);
        }
        reports.push(projected);
    }
    let latest_non_late = recorded
        .iter()
        .rev()
        .copied()
        .find(|rep| !super::v2_compat_content::report_is_late(rep, Some(node)));
    if let Some((summary_text, outcome)) = super::v2_compat_content::node_result(node, latest_non_late) {
        let session_id = node["sessionID"].as_str().filter(|s| valid_id(s, 240)).unwrap_or(coord_sid);
        reports.push(json!({
            "id": truncate_utf16(&format!("rep-{id}"), 240),
            "taskKey": key,
            "sessionId": session_id,
            "outcome": outcome,
            "createdAt": updated_at,
            "excerpt": truncate_utf16(summary_text, 482),
            "bodies": { "summary": body_descriptor(summary_text) },
        }));
    }
    let task_reports = &reports[first..];
    let late_count = task_reports.iter().filter(|rep| rep["late"] == true).count();
    let compact = &task_reports[task_reports.len().saturating_sub(3)..];
    let late_reports: Vec<Value> =
        compact.iter().rev().find(|rep| rep["late"] == true).cloned().into_iter().collect();
    let mut row = json!({
        "id": id,
        "key": key,
        "kind": node["kind"].as_str().unwrap_or("task"),
        "title": title,
        "status": status,
        "blockedBy": blocked_by,
        "order": index as u64,
        "reportCount": task_reports.len(),
        "role": role,
        "createdAt": created_at,
        "updatedAt": updated_at,
        "dependents": dependents,
        "outstandingExecution": status == "dispatching",
        "lateReports": late_reports,
        "bodies": bodies,
    });
    if late_count > 0 {
        row["lateReportCount"] = json!(late_count);
    }
    if let Some(rep) = compact.iter().rev().find(|rep| rep["late"] != true) {
        row["report"] = rep.clone();
    }
    if let Some(child_id) = node["childMissionID"].as_str().filter(|s| valid_id(s, 240)) {
        row["childMissionID"] = json!(child_id);
    }
    if let Some(sid) = node["sessionID"].as_str().filter(|s| valid_id(s, 240)) {
        row["actorSessionId"] = json!(sid);
    }
    (row, status)
}

fn project_tasks_and_reports(doc: &Value) -> (Vec<Value>, Vec<Value>, serde_json::Map<String, Value>, String) {
    let nodes = doc["nodes"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let coord_sid = coordinator_session_id(doc);
    let mut dep_counts: HashMap<&str, u64> = HashMap::new();
    for node in nodes {
        if let Some(blocked) = node["blockedBy"].as_array() {
            for dep in blocked.iter().filter_map(Value::as_str) {
                *dep_counts.entry(dep).or_insert(0) += 1;
            }
        }
    }
    let mut tasks = Vec::with_capacity(nodes.len());
    let mut by_task: HashMap<&str, Vec<&Value>> = HashMap::new();
    for rep in doc["reports"].as_array().into_iter().flatten() {
        if let Some(key) = rep["nodeKey"].as_str().or_else(|| rep["taskKey"].as_str())
            && rep["id"].as_str().is_some_and(|id| valid_id(id, 240))
            && matches!(rep["outcome"].as_str(), Some("progress" | "completed" | "failed" | "blocked"))
        {
            by_task.entry(key).or_default().push(rep);
        }
    }
    let mut reports = Vec::new();
    let mut counts: HashMap<&'static str, u64> = HashMap::new();
    let mut task_rows = Vec::with_capacity(nodes.len());
    for (index, node) in nodes.iter().enumerate() {
        let key = node["key"].as_str().unwrap_or_default();
        let dependents = dep_counts.get(key).copied().unwrap_or(0).min(nodes.len() as u64);
        let recorded = by_task.get(key).map(Vec::as_slice).unwrap_or_default();
        let (mut task, status) = project_task_with_context(node, index, dependents, &coord_sid, &mut reports, recorded);
        if task["reportCount"].as_u64().unwrap_or(0) > 3
            && let Some(history) = super::v2_compat_content::resolve_task_reports_json(doc, key)
        {
            task["bodies"]["reports"] = body_descriptor(&history);
        }
        *counts.entry(status).or_insert(0) += 1;
        task_rows.push(task.to_string());
        tasks.push(task);
    }
    let order = rows_digest(&task_rows);
    let mut count_map = serde_json::Map::new();
    for (status, count) in counts {
        count_map.insert(status.into(), json!(count));
    }
    (tasks, reports, count_map, order)
}

fn project_map_header(doc: &Value, project: &str, canonical: &str, dir: &str) -> Value {
    let (status, run_state) = map_status_and_run_state(doc);
    let coord_sid = coordinator_session_id(doc);
    let title = doc["title"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(|s| truncate_utf16(s, 60));
    let objective = doc["objective"].as_str().unwrap_or_default();
    let excerpt = truncate_utf16(objective, 1004);
    let revision = doc["revision"].as_u64().unwrap_or(1).min(JS_MAX);
    let profiles = doc.get("profiles").filter(|v| v.is_object()).cloned();
    let created_at = doc["createdAt"].as_f64().filter(|v| v.is_finite()).unwrap_or(0.0);
    let updated_at = doc["updatedAt"].as_f64().filter(|v| v.is_finite()).unwrap_or(created_at);
    let raw_canonical = doc["projectCanonical"].as_str().filter(|s| !s.is_empty()).unwrap_or(canonical);
    let project_canonical =
        if raw_canonical.is_empty() { "/".to_owned() } else { truncate_utf16(raw_canonical, 20_000) };
    let mut bodies = serde_json::Map::new();
    if !objective.is_empty() {
        bodies.insert("objective".into(), body_descriptor(objective));
    }
    if let Some(notes) = doc["notes"].as_str().filter(|s| !s.is_empty()) {
        bodies.insert("notes".into(), body_descriptor(notes));
    }
    if let Some(summary) = doc["summary"].as_str().filter(|s| !s.is_empty()) {
        bodies.insert("summary".into(), body_descriptor(summary));
    }
    let (tasks, reports, counts, order) = project_tasks_and_reports(doc);
    let total = tasks.len() as u64;
    let end = total.min(PANEL_PAGE_LIMIT as u64);
    let report_rows: Vec<String> = reports.iter().map(Value::to_string).collect();
    let empty_digest = rows_digest(&[]);
    let reports_digest = rows_digest(&report_rows);
    let mut header = json!({
        "root": {
            "id": doc["id"].as_str().unwrap_or_default(),
            "title": title,
            "excerpt": excerpt,
            "status": status,
            "runState": run_state,
            "revision": revision,
            "projectID": project,
            "projectCanonical": project_canonical,
            "coordinatorSessionId": coord_sid,
            "version": 1,
            "template": normalize_template(doc["template"].as_str()),
            "taskMode": "native",
            "createdAt": created_at,
            "updatedAt": updated_at,
            "historyTruncated": false,
            "bodies": bodies,
        },
        "tasks": {
            "page": {
                "order": order,
                "offset": 0,
                "end": end,
                "total": total,
                "counts": counts,
                "reports": reports.len() as u64,
                "attention": Value::Null,
            },
            "pins": [],
            "reportPins": [],
            "version": order,
        },
        "collections": {
            "actors": {
                "characters": 2,
                "digest": empty_digest,
                "total": actor_count(doc),
                "array": true,
                "order": Value::Null,
            },
            "history": {
                "characters": 2,
                "digest": empty_digest,
                "total": 0,
                "array": true,
                "order": Value::Null,
            },
            "reports": {
                "characters": 2,
                "digest": reports_digest,
                "total": reports.len() as u64,
                "array": true,
                "order": Value::Null,
            },
        },
        "coordinator": {
            "kind": "coordinator",
            "sessionId": coord_sid,
            "location": { "directory": dir },
        },
        "control": Value::Null,
    });
    if let Some(state) = doc.get("autonomy").filter(|_| doc["status"] == "running" || doc["status"] == "paused") {
        header["root"]["autonomy"] = json!({
            "phase": state["phase"], "turns": state["turns"], "tokens": state["tokens"]
        });
    }
    if let Some(profiles) = profiles {
        header["root"]["profiles"] = profiles;
    }
    // Keep the full editable title and schedule at the same revision as the body descriptors.
    let mut edit = json!({
        "title": doc["title"], "parentID": doc["parentID"], "status": doc["status"],
        "inProgress": doc["runs"].as_array().is_some_and(|runs| runs.iter().any(|r| r["status"] == "running")),
    });
    if let Some(schedules) = doc["schedules"].as_array().filter(|s| !s.is_empty()) {
        let when = project_launch_when(schedules, doc["projectCanonical"].as_str());
        edit["launch"] = json!({ "when": when });
        edit["hasEnabledRule"] = json!(schedules.iter().any(|s| s["enabled"] == true));
    }
    header["root"]["edit"] = edit;
    header
}

fn project_task_window(doc: &Value, task_req: &Value) -> Option<Value> {
    let (all_tasks, all_reports, counts, order) = project_tasks_and_reports(doc);
    if let Some(req_order) = task_req["order"].as_str()
        && req_order != order
    {
        return None;
    }
    let total = all_tasks.len() as u64;
    let total_reports = all_reports.len() as u64;
    let ids: Option<HashSet<&str>> =
        task_req.get("ids").and_then(Value::as_array).map(|arr| arr.iter().filter_map(Value::as_str).collect());
    let keys: Option<HashSet<&str>> =
        task_req.get("keys").and_then(Value::as_array).map(|arr| arr.iter().filter_map(Value::as_str).collect());
    let report_ids: HashSet<&str> = task_req
        .get("reportIds")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let named = ids.is_some() || keys.is_some() || task_req.get("attention").is_some();
    let (offset, end, selected_tasks): (u64, u64, Vec<Value>) = if named {
        let matched = all_tasks
            .into_iter()
            .filter(|t| {
                let id_ok = ids.as_ref().is_some_and(|set| t["id"].as_str().is_some_and(|id| set.contains(id)));
                let key_ok = keys.as_ref().is_some_and(|set| t["key"].as_str().is_some_and(|k| set.contains(k)));
                id_ok || key_ok
            })
            .take(PANEL_PAGE_LIMIT)
            .collect();
        (0, 0, matched)
    } else {
        let req_offset = task_req["offset"].as_u64().unwrap_or(0);
        let start = req_offset.min(total);
        let stop = (start + PANEL_PAGE_LIMIT as u64).min(total);
        (start, stop, all_tasks[start as usize..stop as usize].to_vec())
    };
    let selected_keys: HashSet<&str> = selected_tasks.iter().filter_map(|t| t["key"].as_str()).collect();
    // The compact reader accepts three reports per task plus explicitly requested pins.
    let mut counts_by_key = HashMap::new();
    let selected_reports: Vec<Value> = all_reports
        .into_iter()
        .rev()
        .filter(|r| {
            if r["id"].as_str().is_some_and(|id| report_ids.contains(id)) {
                return true;
            }
            let Some(key) = r["taskKey"].as_str().and_then(|k| selected_keys.get(k)) else { return false };
            let count = counts_by_key.entry(*key).or_insert(0);
            *count += 1;
            *count <= 3
        })
        .take(200)
        .collect();
    Some(json!({
        "taskPage": {
            "order": order,
            "offset": offset,
            "end": end,
            "total": total,
            "counts": counts,
            "reports": total_reports,
            "attention": Value::Null,
        },
        "tasks": selected_tasks,
        "reports": selected_reports,
    }))
}

/// This project's Mission summaries, newest first.
async fn list(State(app): State<Shared>, Path(wid): Path<String>) -> Result<Json<Value>, Error> {
    let (opened, docs) = inventory::all(&app, &wid, "summaries").await?;
    let missions: Vec<_> = docs.iter().map(project_summary).collect();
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
    if let Some(profiles) = raw.get("profiles").filter(|v| v.is_object()) {
        input["profiles"] = profiles.clone();
    }
    if let Some(sid) = raw["coordinatorSessionId"].as_str().or_else(|| raw["coordinatorSessionID"].as_str()) {
        input["sessionID"] = json!(sid);
    }
    let (opened, doc) = call_rpc(&app, &wid, "create", input, true).await?;
    if !opened.owns_doc(&doc) {
        return Err(error(Status::BAD_GATEWAY, "Mission ownership mismatch"));
    }
    let response = build_create_response(&doc, &opened.project, &opened.canonical, &opened.dir);
    if let Some(req_id) = raw["requestId"].as_str().filter(|s| valid_id(s, 128)) {
        let mut guard = receipts().lock().unwrap();
        if guard.len() > 256 {
            guard.clear();
        }
        guard.insert((wid, opened.initial, req_id.to_owned()), response.clone());
    }
    Ok(Json(response))
}

fn build_create_response(doc: &Value, project: &str, canonical: &str, dir: &str) -> Value {
    let coord_sid = coordinator_session_id(doc);
    json!({
        "mission": project_created_mission(doc, project, canonical, dir),
        "missionID": doc["id"],
        "coordinatorSessionId": coord_sid,
        "acknowledgement": "fresh",
    })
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
    let found = receipts().lock().unwrap().get(&(wid, opened.initial.clone(), request_id.clone())).cloned();
    match found {
        Some(mut value) if opened.owns_doc(&value["mission"]) => {
            if let Some(obj) = value.as_object_mut() {
                obj.insert("requestId".into(), json!(request_id));
                obj.insert("state".into(), json!("created"));
            }
            Ok(Json(value))
        }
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
    for key in ["expectedRevision", "parentID", "title", "objective", "notes", "template", "schedules", "profiles", "scheduleEnabled"] {
        if let Some(v) = obj.get(key) {
            input.insert(key.into(), v.clone());
        }
    }
    if let Some(launch) = obj.get("launch") {
        if launch.is_null() {
            input.insert("schedules".into(), json!([]));
        } else {
            let (opened, result) = call_rpc(&app, &wid, "document", json!({ "missionID": mission_id }), false).await?;
            let doc = &result["mission"];
            ensure_owned(&opened, doc)?;
            match extract_calendar_schedules(&raw, &raw, calendar_view_id(doc), Some(doc))? {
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

#[allow(clippy::too_many_arguments)]
fn build_control_response(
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
    let request_id = raw["requestId"]
        .as_str()
        .or_else(|| raw["requestID"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let expected_revision = raw["expectedRevision"].as_u64();
    let graceful = raw.get("graceful").and_then(Value::as_bool).filter(|&b| b);

    let (before_opened, before_out) = call_rpc(&app, &wid, "document", json!({ "missionID": mission_id }), false).await?;
    let before_doc = &before_out["mission"];
    ensure_owned(&before_opened, before_doc)?;
    let before_status = before_doc["status"].as_str();
    let before_rev = before_doc["revision"].as_u64();
    let has_schedules = before_doc["schedules"].as_array().is_some_and(|arr| !arr.is_empty());
    let already_paused_by_calendar = action == "pause"
        && graceful == Some(true)
        && has_schedules
        && before_status == Some("paused")
        && expected_revision.is_some_and(|exp| before_rev.is_some_and(|cur| cur > exp));
    if already_paused_by_calendar {
        return Ok(Json(build_control_response(
            before_doc,
            &before_opened.project,
            &before_opened.canonical,
            &before_opened.dir,
            &mission_id,
            action,
            request_id,
            expected_revision,
            graceful,
            None,
            &json!([mission_id]),
        )));
    }
    if let (Some(exp), Some(cur)) = (expected_revision, before_rev)
        && cur != exp
    {
        return Err((
            Status::CONFLICT,
            Json(json!({
                "error": "Mission revision conflict",
                "code": "revision-conflict",
            })),
        ));
    }
    let ack_coordinator = before_doc["sessionID"]
        .as_str()
        .filter(|s| valid_id(s, 240))
        .is_none()
        .then(|| coordinator_session_id(before_doc));
    let has_running_run = before_doc["runs"]
        .as_array()
        .is_some_and(|runs| runs.iter().any(|run| run["status"].as_str() == Some("running")));
    let rpc_action = if action == "start" && before_status == Some("paused") && (!has_schedules || has_running_run) {
        "resume"
    } else {
        action
    };

    let (opened, out) =
        call_rpc(&app, &wid, "control", json!({ "missionID": mission_id, "action": rpc_action }), true).await?;
    let mission_doc = out
        .get("mission")
        .filter(|v| v.is_object())
        .ok_or_else(|| error(Status::BAD_GATEWAY, "Malformed Mission control response"))?;
    ensure_owned(&opened, mission_doc)?;
    Ok(Json(build_control_response(
        mission_doc,
        &opened.project,
        &opened.canonical,
        &opened.dir,
        &mission_id,
        action,
        request_id,
        expected_revision,
        graceful,
        ack_coordinator.as_deref(),
        &out["affectedIDs"],
    )))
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
    let (opened, out) = call_rpc(&app, &wid, "document", json!({ "missionID": mission_id }), false).await?;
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
    if query.get("offset").is_some_and(|raw| raw.parse::<u64>().is_err()) {
        return Err(error(Status::BAD_REQUEST, "Invalid content offset"));
    }
    match call_rpc(&app, &wid, "document", json!({ "missionID": mission_id }), false).await {
        Ok((opened, out)) => {
            let doc = &out["mission"];
            if !opened.owns_doc(doc) {
                return Ok(Json(json!({
                    "available": true,
                    "version": 1,
                    "projectID": opened.project,
                    "missionID": mission_id,
                    "refused": "mission-not-found",
                })));
            }
            Ok(Json(build_content_response(&opened.project, &mission_id, doc, &query)))
        }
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

async fn tasks(
    State(app): State<Shared>,
    Path((wid, mission_id)): Path<(String, String)>,
) -> Result<Json<Value>, Error> {
    if !valid_id(&mission_id, 240) {
        return Err(error(Status::BAD_REQUEST, "Invalid Mission ID"));
    }
    let (opened, out) = call_rpc(&app, &wid, "document", json!({ "missionID": mission_id }), false).await?;
    ensure_owned(&opened, &out["mission"])?;
    let rows = project_tasks_and_reports(&out["mission"]).0;
    Ok(Json(json!({
        "available": true,
        "version": 1,
        "projectID": opened.project,
        "missionID": mission_id,
        "tasks": rows,
    })))
}

fn page_pieces(rows: &[String]) -> Vec<Value> {
    rows.iter()
        .enumerate()
        .map(|(index, text)| json!({ "index": index, "offset": 0, "characters": text.encode_utf16().count(), "text": text }))
        .collect()
}

/// Size of one JSON-escaped character as `serde_json` writes it.
fn escaped_len(c: char) -> usize {
    match c {
        '"' | '\\' | '\u{8}' | '\u{c}' | '\n' | '\r' | '\t' => 2,
        c if c < ' ' => 6,
        c => c.len_utf8(),
    }
}

/// Re-slices a built page so each response stays under the client's 64 KiB body limit.
/// The client resumes with `cursor` (row index, UTF-16 offset) until `next` is null.
fn paginate(envelope: &mut Value, cursor: Option<&Value>) {
    if cursor.is_some_and(|c| envelope.get("page").is_some_and(|page| c["digest"] != page["digest"])) {
        *envelope = json!({ "available": false, "reason": "changed" });
        return;
    }
    let Some(page) = envelope.get_mut("page") else { return };
    let rows: Vec<String> = page["pieces"]
        .as_array()
        .map(|pieces| pieces.iter().map(|p| p["text"].as_str().unwrap_or_default().to_owned()).collect())
        .unwrap_or_default();
    let mut index = cursor.and_then(|c| c["index"].as_u64()).unwrap_or(0) as usize;
    let mut offset = cursor.and_then(|c| c["offset"].as_u64()).unwrap_or(0) as usize;
    let mut budget = PAGE_SLICE_BYTES;
    let mut pieces = Vec::new();
    while index < rows.len() && budget > 0 && pieces.len() < PANEL_PAGE_LIMIT {
        let text = &rows[index];
        let characters = text.encode_utf16().count();
        let (mut units, mut start) = (0, text.len());
        for (at, c) in text.char_indices() {
            if units >= offset {
                start = at;
                break;
            }
            units += c.len_utf16();
        }
        // `units` is the character boundary at or after the requested offset.
        let (mut stop, mut taken) = (start, units);
        for c in text[start..].chars() {
            let cost = escaped_len(c);
            if cost > budget && stop > start {
                break;
            }
            budget = budget.saturating_sub(cost);
            stop += c.len_utf8();
            taken += c.len_utf16();
        }
        pieces.push(json!({ "index": index, "offset": units, "characters": characters, "text": &text[start..stop] }));
        if taken < characters {
            offset = taken;
            break;
        }
        index += 1;
        offset = 0;
    }
    page["next"] = if index < rows.len() {
        json!({ "digest": page["digest"], "index": index, "offset": offset })
    } else {
        Value::Null
    };
    page["pieces"] = json!(pieces);
}

fn build_list_page_envelope(source: &str, project: &str, all_rows: &[String], req: &Value) -> Value {
    let start = req["window"]["offset"].as_u64().unwrap_or(0).min(all_rows.len() as u64) as usize;
    let end = (start + PANEL_PAGE_LIMIT).min(all_rows.len());
    list_window(source, project, &all_rows[start..end], all_rows.len(), &rows_digest(all_rows), req)
}

fn list_window(source: &str, project: &str, slice: &[String], total: usize, order: &str, req: &Value) -> Value {
    if let Some(expected_order) = req["window"]["order"].as_str()
        && expected_order != order
    {
        return json!({ "available": false, "reason": "changed" });
    }
    let start = req["window"]["offset"].as_u64().unwrap_or(0).min(total as u64);
    let end = start + slice.len() as u64;
    let page_digest = rows_digest(slice);
    let finish_high_water =
        if source == "summaries" && req["initial"].as_bool() == Some(true) && req.get("cursor").is_none() {
            json!(0)
        } else {
            Value::Null
        };
    json!({
        "available": true,
        "version": 1,
        "projectID": project,
        "source": source,
        "finishHighWater": finish_high_water,
        "discardedEvents": 0,
        "controlUnavailable": false,
        "notificationUnavailable": false,
        "cleanupUnavailable": false,
        "window": { "offset": start, "end": end, "total": total, "order": order },
        "missionID": Value::Null,
        "revision": Value::Null,
        "header": Value::Null,
        "field": Value::Null,
        "part": Value::Null,
        "phase": Value::Null,
        "observedAt": Value::Null,
        "taskMarksThrough": Value::Null,
        "page": { "digest": page_digest, "total": slice.len(), "pieces": page_pieces(slice), "next": Value::Null },
    })
}

fn build_mission_header_envelope(project: &str, canonical: &str, dir: &str, mission_id: &str, doc: &Value) -> Value {
    let rev = doc["revision"].as_u64().unwrap_or(1).min(JS_MAX);
    let rows = vec![project_map_header(doc, project, canonical, dir).to_string()];
    let digest = rows_digest(&rows);
    json!({
        "available": true,
        "version": 1,
        "projectID": project,
        "source": "mission",
        "finishHighWater": Value::Null,
        "discardedEvents": 0,
        "controlUnavailable": false,
        "notificationUnavailable": false,
        "cleanupUnavailable": false,
        "window": Value::Null,
        "missionID": mission_id,
        "revision": rev,
        "header": true,
        "field": Value::Null,
        "part": Value::Null,
        "phase": Value::Null,
        "observedAt": Value::Null,
        "taskMarksThrough": Value::Null,
        "page": { "digest": digest, "total": 1, "pieces": page_pieces(&rows), "next": Value::Null },
    })
}

fn build_tasks_envelope(project: &str, mission_id: &str, doc: &Value, task_req: &Value) -> Value {
    let Some(window_obj) = project_task_window(doc, task_req) else {
        return json!({ "available": false, "reason": "changed" });
    };
    let rev = doc["revision"].as_u64().unwrap_or(1).min(JS_MAX);
    let rows = vec![window_obj.to_string()];
    let digest = rows_digest(&rows);
    json!({
        "available": true,
        "version": 1,
        "projectID": project,
        "source": "tasks",
        "finishHighWater": Value::Null,
        "discardedEvents": 0,
        "controlUnavailable": false,
        "notificationUnavailable": false,
        "cleanupUnavailable": false,
        "window": Value::Null,
        "missionID": mission_id,
        "revision": rev,
        "header": Value::Null,
        "field": Value::Null,
        "part": Value::Null,
        "phase": Value::Null,
        "observedAt": Value::Null,
        "taskMarksThrough": Value::Null,
        "page": { "digest": digest, "total": 1, "pieces": page_pieces(&rows), "next": Value::Null },
    })
}

fn build_task_marks_envelope(project: &str, mission_id: &str, doc: &Value, req: &Value) -> Value {
    let rev = doc["revision"].as_u64().unwrap_or(1).min(JS_MAX);
    let nodes = doc["nodes"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let mut marks: Vec<(bool, f64, String)> = Vec::with_capacity(nodes.len());
    let mut through = doc["updatedAt"].as_f64().filter(|v| v.is_finite() && *v >= 0.0).unwrap_or(0.0);
    for (index, node) in nodes.iter().enumerate() {
        let status = map_node_status(node["status"].as_str().unwrap_or("ready"));
        let id = node["id"]
            .as_str()
            .filter(|s| valid_id(s, 240))
            .map(str::to_owned)
            .unwrap_or_else(|| format!("node-{index}"));
        let key = node["key"]
            .as_str()
            .filter(|s| valid_id(s, 64))
            .map(str::to_owned)
            .unwrap_or_else(|| truncate_utf16(&id, 64));
        let updated_at = node["updatedAt"].as_f64().filter(|v| v.is_finite() && *v >= 0.0).unwrap_or(0.0);
        if updated_at > through {
            through = updated_at;
        }
        let sid = node["sessionID"].as_str().filter(|s| valid_id(s, 240));
        let live = !matches!(status, "completed" | "failed" | "withdrawn");
        let row = json!({
            "id": id,
            "key": key,
            "status": status,
            "updatedAt": updated_at,
            "actorSessionId": sid,
            "replacedByTaskKey": Value::Null,
        });
        marks.push((live, updated_at, row.to_string()));
    }
    marks.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.total_cmp(&a.1)));
    let all_rows: Vec<String> = marks.into_iter().map(|(_, _, r)| r).collect();
    let order = rows_digest(&all_rows);
    if let Some(expected_order) = req["window"]["order"].as_str()
        && expected_order != order
    {
        return json!({ "available": false, "reason": "changed" });
    }
    let total = all_rows.len() as u64;
    let start = req["window"]["offset"].as_u64().unwrap_or(0).min(total);
    let end = (start + PANEL_PAGE_LIMIT as u64).min(total);
    let slice = &all_rows[start as usize..end as usize];
    json!({
        "available": true,
        "version": 1,
        "projectID": project,
        "source": "task-marks",
        "finishHighWater": Value::Null,
        "discardedEvents": 0,
        "controlUnavailable": false,
        "notificationUnavailable": false,
        "cleanupUnavailable": false,
        "window": { "offset": start, "end": end, "total": total, "order": order },
        "missionID": mission_id,
        "revision": rev,
        "header": Value::Null,
        "field": Value::Null,
        "part": Value::Null,
        "phase": Value::Null,
        "observedAt": Value::Null,
        "taskMarksThrough": through,
        "page": { "digest": rows_digest(slice), "total": slice.len(), "pieces": page_pieces(slice), "next": Value::Null },
    })
}

fn build_activity_envelope(project: &str, dir: &str, mission_id: &str, doc: &Value, req: &Value) -> Value {
    let rev = doc["revision"].as_u64().unwrap_or(1).min(JS_MAX);
    let (status, run_state) = map_status_and_run_state(doc);
    let coord_sid = coordinator_session_id(doc);
    let title = doc["title"].as_str().filter(|s| !s.is_empty()).unwrap_or("Coordinator");
    let all_actors = vec![json!({
        "sessionId": coord_sid,
        "title": title,
        "location": { "directory": dir },
        "reportOwed": false,
        "callOpen": false,
        "taskContext": Value::Null,
    })];
    let actor_rows: Vec<String> = all_actors.iter().map(Value::to_string).collect();
    let actor_order = rows_digest(&actor_rows);
    if let Some(expected_order) = req["actorOrder"].as_str()
        && expected_order != actor_order
    {
        return json!({ "available": false, "reason": "changed" });
    }
    let total = all_actors.len() as u64;
    let offset = req["actorOffset"].as_u64().unwrap_or(0).min(total);
    let end = (offset + ACTOR_PAGE_LIMIT as u64).min(total);
    let slice = all_actors[offset as usize..end as usize].to_vec();
    let observed_at = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as f64).unwrap_or(0.0);
    let obs = json!({
        "context": {
            "id": mission_id,
            "projectID": project,
            "revision": rev,
            "status": status,
            "runState": run_state,
            "coordinatorSessionId": coord_sid,
            "actors": slice,
            "actorPage": { "order": actor_order, "offset": offset, "end": end, "total": total },
            "discardedEvents": 0,
            "controlUnavailable": false,
            "notificationUnavailable": false,
            "cleanupUnavailable": false,
            "control": Value::Null,
        },
        "coverage": "observed",
        "requests": { "state": "observed", "items": [] },
        "activity": {
            "actors": [],
            "family": { "state": "observed", "members": [] },
        },
    });
    let rows = vec![obs.to_string()];
    json!({
        "available": true,
        "version": 1,
        "projectID": project,
        "source": "activity",
        "finishHighWater": Value::Null,
        "discardedEvents": 0,
        "controlUnavailable": false,
        "notificationUnavailable": false,
        "cleanupUnavailable": false,
        "window": Value::Null,
        "missionID": mission_id,
        "revision": rev,
        "header": Value::Null,
        "field": Value::Null,
        "part": Value::Null,
        "phase": "observed",
        "observedAt": observed_at,
        "taskMarksThrough": Value::Null,
        "page": { "digest": rows_digest(&rows), "total": 1, "pieces": page_pieces(&rows), "next": Value::Null },
    })
}

async fn panel_page(
    State(app): State<Shared>,
    Path(wid): Path<String>,
    Json(req): Json<Value>,
) -> Result<Json<Value>, Error> {
    let mut envelope = panel_envelope(&app, &wid, &req).await?;
    paginate(&mut envelope, req.get("cursor"));
    Ok(Json(envelope))
}

async fn panel_envelope(app: &App, wid: &str, req: &Value) -> Result<Value, Error> {
    let source = req["source"].as_str().unwrap_or("summaries");
    match source {
        "summaries" => {
            let offset = req["window"]["offset"].as_u64().unwrap_or(0).min(JS_MAX) as usize;
            let (opened, page) = inventory::page(app, wid, "summaries", offset).await?;
            let list: Vec<String> = page.missions.iter().map(|doc| project_summary(doc).to_string()).collect();
            Ok(list_window("summaries", &opened.project, &list, page.total, &page.order, req))
        }
        "cleanups" => {
            let opened = open_workspace(app, wid).await?;
            opened.verify_fence(app, wid)?;
            Ok(build_list_page_envelope("cleanups", &opened.project, &[], req))
        }
        "mission" | "tasks" | "task-marks" | "activity" => {
            let mission_id = req["missionID"]
                .as_str()
                .or_else(|| req["task"]["missionID"].as_str())
                .filter(|s| valid_id(s, 240))
                .ok_or_else(|| error(Status::BAD_REQUEST, "Missing missionID"))?;
            let (opened, out) = call_rpc(app, wid, "document", json!({ "missionID": mission_id }), false).await?;
            let doc = &out["mission"];
            ensure_owned(&opened, doc)?;
            Ok(match source {
                "mission" => {
                    build_mission_header_envelope(&opened.project, &opened.canonical, &opened.dir, mission_id, doc)
                }
                "tasks" => build_tasks_envelope(&opened.project, mission_id, doc, &req["task"]),
                "task-marks" => build_task_marks_envelope(&opened.project, mission_id, doc, req),
                "activity" => build_activity_envelope(&opened.project, &opened.dir, mission_id, doc, req),
                _ => unreachable!(),
            })
        }
        _ => Err(error(Status::BAD_REQUEST, "Unsupported panel-page source")),
    }
}

fn calendar_unsupported_event() -> Error {
    (
        Status::UNPROCESSABLE_ENTITY,
        Json(json!({
            "error": "Mission calendar requires a cron schedule",
            "code": "calendar-unsupported",
            "reason": "event",
        })),
    )
}

fn is_active_calendar_doc(doc: &Value) -> bool {
    !matches!(doc["status"].as_str(), Some("completed" | "failed" | "stopped"))
        && doc["schedules"].as_array().is_some_and(|arr| !arr.is_empty())
}

async fn resolve_calendar_mission(app: &Shared, wid: &str, calendar_id: &str) -> Result<Option<(String, Value)>, Error> {
    let (_, docs) = inventory::all(app, wid, "calendars").await?;
    let found = docs.into_iter().find_map(|doc| {
        let id = doc["id"].as_str()?.to_owned();
        (is_active_calendar_doc(&doc) && (id == calendar_id || calendar_view_id(&doc) == Some(calendar_id)))
            .then_some((id, doc))
    });
    Ok(found)
}

async fn list_calendars_response(app: &Shared, wid: &str) -> Result<Json<Value>, Error> {
    let (opened, docs) = inventory::all(app, wid, "calendars").await?;
    let owned_docs: Vec<&Value> = docs.iter().filter(|doc| is_active_calendar_doc(doc)).collect();
    let mut automation_ids: HashSet<String> = HashSet::new();
    for doc in &owned_docs {
        if let Some(schedules) = doc["schedules"].as_array() {
            for sched in schedules {
                if let Some(aid) = sched["automationID"].as_str().filter(|s| valid_id(s, 240)) {
                    automation_ids.insert(aid.to_owned());
                }
            }
        }
    }
    let automations = fetch_live_automations(app, &opened, &automation_ids).await;
    if !automation_ids.is_empty() {
        opened.verify_fence(app, wid)?;
    }
    let mut seen_ids: HashSet<String> = HashSet::new();
    let calendars: Vec<Value> = owned_docs
        .into_iter()
        .filter_map(|doc| project_calendar_view(doc, &automations))
        .filter(|view| view["id"].as_str().is_some_and(|id| seen_ids.insert(id.to_owned())))
        .collect();
    Ok(Json(json!({ "calendars": calendars })))
}

async fn calendars_list(State(app): State<Shared>, Path(wid): Path<String>) -> Result<Json<Value>, Error> {
    list_calendars_response(&app, &wid).await
}

fn tag_calendar_schedules(mut schedules: Vec<Value>, calendar_id: Option<&str>) -> Vec<Value> {
    if let (Some(cid), Some(first)) = (calendar_id, schedules.first_mut())
        && let Some(obj) = first.as_object_mut()
    {
        obj.insert("id".into(), json!(format!("{CAL_ID_PREFIX}{cid}")));
    }
    schedules
}

fn parse_launch_condition(item: &Value) -> Option<Value> {
    let kind = item["kind"].as_str()?;
    match kind {
        "files-changed" => {
            let raw_paths = item["paths"].as_array()?;
            let mut paths = Vec::with_capacity(raw_paths.len());
            for entry in raw_paths {
                let p = entry.as_str().map(str::trim).filter(|s| !s.is_empty())?;
                paths.push(Value::String(p.to_owned()));
            }
            if paths.is_empty() || paths.len() > 128 {
                return None;
            }
            Some(json!({ "kind": "files-changed", "paths": paths }))
        }
        "branch-commits" => {
            let git_ref = item["ref"].as_str().map(str::trim).filter(|s| !s.is_empty())?;
            let mut obj = serde_json::Map::new();
            obj.insert("kind".into(), json!("branch-commits"));
            obj.insert("ref".into(), json!(git_ref));
            if let Some(dir) = item["directory"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                obj.insert("directory".into(), json!(dir));
            }
            Some(Value::Object(obj))
        }
        "remote-branch-commits" => {
            let provider = item["provider"].as_str().filter(|p| matches!(*p, "github" | "gitlab" | "gitea"))?;
            let host = item["host"].as_str().map(str::trim).filter(|s| !s.is_empty())?;
            let repo = item["repository"].as_str().map(str::trim).filter(|s| !s.is_empty())?;
            let git_ref = item["ref"].as_str().map(str::trim).filter(|s| !s.is_empty())?;
            Some(json!({
                "kind": "remote-branch-commits",
                "provider": provider,
                "host": host,
                "repository": repo,
                "ref": git_ref,
            }))
        }
        "repository-activity" => {
            let provider = item["provider"].as_str().filter(|p| matches!(*p, "github" | "gitlab" | "gitea"))?;
            let host = item["host"].as_str().map(str::trim).filter(|s| !s.is_empty())?;
            let repo = item["repository"].as_str().map(str::trim).filter(|s| !s.is_empty())?;
            let mut obj = serde_json::Map::new();
            obj.insert("kind".into(), json!("repository-activity"));
            obj.insert("provider".into(), json!(provider));
            obj.insert("host".into(), json!(host));
            obj.insert("repository".into(), json!(repo));
            if let Some(raw_event) = item.get("event").filter(|v| !v.is_null()) {
                let mapped = match raw_event.as_str() {
                    Some("pull-request-created" | "pull-request-opened") => "pull-request-opened",
                    Some("pull-request-merged") => "pull-request-merged",
                    Some("issue-created") => "issue-created",
                    _ => return None,
                };
                obj.insert("event".into(), json!(mapped));
            } else {
                let activity = item["activity"]
                    .as_str()
                    .filter(|a| matches!(*a, "issues" | "pull-requests" | "releases" | "all"))?;
                obj.insert("activity".into(), json!(activity));
            }
            if let Some(author) = item["author"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                obj.insert("author".into(), json!(author));
            }
            Some(Value::Object(obj))
        }
        "github-notification" => {
            let mut obj = serde_json::Map::new();
            obj.insert("kind".into(), json!("github-notification"));
            if let Some(repo) = item["repository"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                obj.insert("repository".into(), json!(repo));
            }
            Some(Value::Object(obj))
        }
        "github-security-alert" => {
            let repo = item["repository"].as_str().map(str::trim).filter(|s| !s.is_empty())?;
            Some(json!({ "kind": "github-security-alert", "repository": repo }))
        }
        "github-pull-request" | "github-issue" => {
            let repo = item["repository"].as_str().map(str::trim).filter(|s| !s.is_empty())?;
            let mut obj = serde_json::Map::new();
            obj.insert("kind".into(), json!(kind));
            obj.insert("repository".into(), json!(repo));
            if let Some(author) = item["author"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                obj.insert("author".into(), json!(author));
            }
            Some(Value::Object(obj))
        }
        _ => None,
    }
}

pub(super) fn rebuild_schedules_from_launch_when(
    when: &[Value],
    calendar_id: Option<&str>,
    stored_schedules: Option<&[Value]>,
    default_directory: Option<&str>,
) -> Vec<Value> {
    if when.is_empty() {
        return Vec::new();
    }
    let mut triggers: Vec<Value> = Vec::new();
    let mut conditions: Vec<Value> = Vec::new();
    for item in when {
        match item["kind"].as_str() {
            Some("cron") => {
                if !conditions.is_empty() {
                    return Vec::new();
                }
                let Some(cron) = item["expression"].as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                    return Vec::new();
                };
                let tz = item["zone"].as_str().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("UTC");
                triggers.push(json!({ "type": "cron", "cron": cron, "tz": tz }));
            }
            // A one-time launch at a wall-clock date and time in its zone (OpenCode's `at` trigger).
            Some("at") => {
                if !conditions.is_empty() {
                    return Vec::new();
                }
                let Some(at) = item["at"].as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                    return Vec::new();
                };
                let tz = item["zone"].as_str().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("UTC");
                triggers.push(json!({ "type": "at", "at": at, "tz": tz }));
            }
            _ => {
                let Some(cond) = parse_launch_condition(item) else {
                    return Vec::new();
                };
                conditions.push(cond);
            }
        }
    }
    // Conditions watch on a schedule; a one-time launch carries none.
    if !conditions.is_empty() && triggers.iter().any(|t| t["type"] == "at") {
        return Vec::new();
    }
    if triggers.is_empty() && !conditions.is_empty() {
        triggers.push(json!({ "type": "every", "every": "15 minutes" }));
    }
    if triggers.is_empty() || triggers.len() > 16 {
        return Vec::new();
    }
    let mut schedules: Vec<Value> = triggers
        .into_iter()
        .enumerate()
        .map(|(index, trigger)| {
            let mut sched = json!({
                "id": format!("sch_{index}"),
                "name": format!("Schedule {}", index + 1),
                "kind": "mission",
                "enabled": true,
                "trigger": trigger,
            });
            if !conditions.is_empty() {
                sched["conditions"] = Value::Array(conditions.clone());
            }
            sched
        })
        .collect();

    let Some(stored) = stored_schedules else {
        return tag_calendar_schedules(schedules, calendar_id);
    };

    let stored_keys: Vec<Option<String>> =
        stored.iter().map(|s| canonical_schedule_content_key(s, default_directory)).collect();
    let mut reserved_ids: HashSet<String> =
        stored.iter().filter_map(|s| s["id"].as_str().filter(|id| !id.is_empty()).map(str::to_owned)).collect();
    let mut used_stored = vec![false; stored.len()];
    let mut matched = vec![false; schedules.len()];

    for (i, sched) in schedules.iter_mut().enumerate() {
        let Some(key) = canonical_schedule_content_key(sched, default_directory) else {
            continue;
        };
        if let Some(j) = stored_keys
            .iter()
            .enumerate()
            .find_map(|(j, stored_key)| (!used_stored[j] && stored_key.as_deref() == Some(key.as_str())).then_some(j))
        {
            used_stored[j] = true;
            matched[i] = true;
            if let Some(id) = stored[j]["id"].as_str().filter(|s| !s.is_empty()) {
                sched["id"] = json!(id);
            }
            if let Some(name) = stored[j]["name"].as_str().filter(|s| !s.is_empty()) {
                sched["name"] = json!(name);
            }
            if let Some(trigger) = stored[j].get("trigger").filter(|v| v.is_object()) {
                sched["trigger"] = trigger.clone();
            }
            match stored[j].get("conditions") {
                Some(conds) if !conds.is_null() => {
                    sched["conditions"] = conds.clone();
                }
                _ => {
                    if let Some(obj) = sched.as_object_mut() {
                        obj.remove("conditions");
                    }
                }
            }
        }
    }

    let cal_tag = calendar_id.map(|cid| format!("{CAL_ID_PREFIX}{cid}"));
    let stored_has_cal_tag =
        cal_tag.as_deref().is_some_and(|tag| stored.iter().any(|s| s["id"].as_str() == Some(tag)));
    let mut has_cal_tag = cal_tag
        .as_deref()
        .is_some_and(|tag| schedules.iter().enumerate().any(|(i, s)| matched[i] && s["id"].as_str() == Some(tag)));

    let mut next_idx = 0usize;
    for (i, sched) in schedules.iter_mut().enumerate() {
        if matched[i] {
            continue;
        }
        let id = if stored_has_cal_tag
            && !has_cal_tag
            && let Some(tag) = cal_tag.as_ref()
        {
            has_cal_tag = true;
            reserved_ids.insert(tag.clone());
            tag.clone()
        } else {
            loop {
                let candidate = format!("sch_{next_idx}");
                next_idx += 1;
                if reserved_ids.insert(candidate.clone()) {
                    break candidate;
                }
            }
        };
        sched["id"] = json!(id);
        sched["name"] = json!(format!("Schedule {}", i + 1));
    }

    schedules
}

enum CalendarSchedulesUpdate {
    None,
    Unchanged,
    Replace(Value),
}

fn extract_calendar_schedules(
    raw: &Value,
    cfg: &Value,
    calendar_id: Option<&str>,
    stored_doc: Option<&Value>,
) -> Result<CalendarSchedulesUpdate, Error> {
    if let Some(arr) = raw.get("schedules").and_then(Value::as_array) {
        return Ok(CalendarSchedulesUpdate::Replace(Value::Array(tag_calendar_schedules(arr.clone(), calendar_id))));
    }
    if let Some(arr) = cfg.get("schedules").and_then(Value::as_array) {
        return Ok(CalendarSchedulesUpdate::Replace(Value::Array(tag_calendar_schedules(arr.clone(), calendar_id))));
    }
    if let Some(when) = cfg.get("launch").and_then(|l| l.get("when")).and_then(Value::as_array) {
        let stored_schedules = stored_doc.and_then(|d| d["schedules"].as_array()).map(Vec::as_slice);
        let default_dir = stored_doc.and_then(|d| d["projectCanonical"].as_str()).map(str::trim).filter(|s| !s.is_empty());
        let list = rebuild_schedules_from_launch_when(when, calendar_id, stored_schedules, default_dir);
        if list.is_empty() {
            return Err(calendar_unsupported_event());
        }
        if stored_schedules.is_some_and(|s| schedules_equal(s, &list, default_dir, true)) {
            return Ok(CalendarSchedulesUpdate::Unchanged);
        }
        return Ok(CalendarSchedulesUpdate::Replace(Value::Array(list)));
    }
    Ok(CalendarSchedulesUpdate::None)
}

fn calendar_missing() -> Error {
    (Status::NOT_FOUND, Json(json!({ "error": "Calendar not found", "code": "calendar-missing" })))
}

fn calendar_invalid_input(message: &str) -> Error {
    (Status::BAD_REQUEST, Json(json!({ "error": message, "code": "calendar-input-invalid" })))
}

fn build_calendar_create_input(raw: &Value, calendar_id: Option<&str>) -> Result<Value, Error> {
    let Some(obj) = raw.as_object() else {
        return Err(calendar_invalid_input("Invalid calendar creation payload"));
    };
    let cfg = obj.get("configuration").filter(|v| v.is_object()).unwrap_or(raw);
    let objective = cfg["objective"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| calendar_invalid_input("Calendar objective is required"))?;
    let title = cfg["title"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| truncate_utf16(objective, 80));
    let schedules = match extract_calendar_schedules(raw, cfg, calendar_id, None)? {
        CalendarSchedulesUpdate::Replace(v) if v.as_array().is_some_and(|arr| !arr.is_empty()) => v,
        _ => return Err(calendar_unsupported_event()),
    };
    let mut input = json!({
        "title": title,
        "objective": objective,
        "template": normalize_template(cfg["template"].as_str()),
        "start": false,
        "schedules": schedules,
    });
    if let Some(notes) = cfg["notes"].as_str().filter(|s| !s.is_empty()) {
        input["notes"] = json!(notes);
    }
    if let Some(profiles) = cfg.get("profiles").filter(|v| v.is_object()) {
        input["profiles"] = profiles.clone();
    }
    if let Some(parent_id) = cfg["parentID"].as_str().or_else(|| raw["parentID"].as_str()).filter(|s| valid_id(s, 240))
    {
        input["parentID"] = json!(parent_id);
    }
    if let Some(sid) = cfg["coordinatorSessionID"]
        .as_str()
        .or_else(|| cfg["coordinatorSessionId"].as_str())
        .or_else(|| raw["coordinatorSessionID"].as_str())
        .or_else(|| raw["coordinatorSessionId"].as_str())
        .filter(|s| valid_id(s, 240))
    {
        input["sessionID"] = json!(sid);
    }
    Ok(input)
}

async fn pause_created_calendar_if_requested(app: &Shared, wid: &str, raw: &Value, doc: &Value) -> Result<(), Error> {
    if raw.get("paused").and_then(Value::as_bool) != Some(true) {
        return Ok(());
    }
    let Some(mission_id) = doc["id"].as_str().filter(|s| valid_id(s, 240)) else {
        return Ok(());
    };
    let (opened, out) =
        call_rpc(app, wid, "control", json!({ "missionID": mission_id, "action": "pause" }), true).await?;
    if let Some(mission) = out.get("mission").filter(|v| v.is_object()) {
        ensure_owned(&opened, mission)?;
    }
    Ok(())
}

async fn calendars_create(
    State(app): State<Shared>,
    Path(wid): Path<String>,
    Json(raw): Json<Value>,
) -> Result<Json<Value>, Error> {
    let input = build_calendar_create_input(&raw, None)?;
    let (opened, doc) = call_rpc(&app, &wid, "create", input, true).await?;
    ensure_owned(&opened, &doc)?;
    pause_created_calendar_if_requested(&app, &wid, &raw, &doc).await?;
    list_calendars_response(&app, &wid).await
}

fn build_calendar_save_input(
    mission_id: &str,
    calendar_id: &str,
    raw: &Value,
    stored_doc: Option<&Value>,
) -> Result<Option<Value>, Error> {
    let Some(root) = raw.as_object() else {
        return Err(calendar_invalid_input("Invalid calendar update payload"));
    };
    let cfg = root.get("configuration").filter(|v| v.is_object()).unwrap_or(raw);
    let Some(obj) = cfg.as_object() else {
        return Err(calendar_invalid_input("Invalid calendar update payload"));
    };
    let mut input = serde_json::Map::new();
    input.insert("missionID".into(), json!(mission_id));
    for key in ["title", "objective", "notes", "template", "profiles"] {
        if let Some(v) = obj.get(key).filter(|v| !v.is_null()) {
            input.insert(key.into(), v.clone());
        }
    }
    let mut saw_unchanged_schedules = false;
    match extract_calendar_schedules(raw, cfg, Some(calendar_id), stored_doc)? {
        CalendarSchedulesUpdate::Replace(schedules) => {
            input.insert("schedules".into(), schedules);
        }
        CalendarSchedulesUpdate::Unchanged => {
            saw_unchanged_schedules = true;
        }
        CalendarSchedulesUpdate::None => {}
    }
    if input.len() <= 1 {
        if saw_unchanged_schedules {
            return Ok(None);
        }
        return Err(calendar_invalid_input("Empty calendar update payload"));
    }
    Ok(Some(Value::Object(input)))
}

#[derive(Debug, PartialEq)]
enum CalendarSavePlan {
    Noop,
    Update(Value),
    Create(Value),
}

fn is_calendar_create_request(raw: &Value) -> bool {
    raw.get("configuration").is_some_and(Value::is_object) && raw.get("paused").and_then(Value::as_bool).is_some()
}

fn plan_calendar_save(
    calendar_id: &str,
    raw: &Value,
    existing: Option<(&str, &Value)>,
) -> Result<CalendarSavePlan, Error> {
    if let Some((mission_id, stored_doc)) = existing {
        return Ok(match build_calendar_save_input(mission_id, calendar_id, raw, Some(stored_doc))? {
            Some(input) => CalendarSavePlan::Update(input),
            None => CalendarSavePlan::Noop,
        });
    }
    if is_calendar_create_request(raw) {
        return Ok(CalendarSavePlan::Create(build_calendar_create_input(raw, Some(calendar_id))?));
    }
    Err(calendar_missing())
}

async fn calendars_save(
    State(app): State<Shared>,
    Path((wid, calendar_id)): Path<(String, String)>,
    Json(raw): Json<Value>,
) -> Result<Json<Value>, Error> {
    if !valid_id(&calendar_id, 240) {
        return Err(calendar_invalid_input("Invalid calendar ID"));
    }
    let existing = resolve_calendar_mission(&app, &wid, &calendar_id).await?;
    match plan_calendar_save(&calendar_id, &raw, existing.as_ref().map(|(id, doc)| (id.as_str(), doc)))? {
        CalendarSavePlan::Noop => {}
        CalendarSavePlan::Update(input) => {
            let (opened, doc) = call_rpc(&app, &wid, "update", input, true).await?;
            ensure_owned(&opened, &doc)?;
        }
        CalendarSavePlan::Create(create_input) => {
            let (opened, doc) = call_rpc(&app, &wid, "create", create_input, true).await?;
            ensure_owned(&opened, &doc)?;
            pause_created_calendar_if_requested(&app, &wid, &raw, &doc).await?;
        }
    }
    list_calendars_response(&app, &wid).await
}

async fn calendars_delete(
    State(app): State<Shared>,
    Path((wid, calendar_id)): Path<(String, String)>,
) -> Result<Json<Value>, Error> {
    if !valid_id(&calendar_id, 240) {
        return Err(calendar_invalid_input("Invalid calendar ID"));
    }
    let (mission_id, _) = resolve_calendar_mission(&app, &wid, &calendar_id).await?.ok_or_else(calendar_missing)?;
    let (opened, doc) =
        call_rpc(&app, &wid, "update", json!({ "missionID": mission_id, "schedules": [] }), true).await?;
    ensure_owned(&opened, &doc)?;
    let has_running_run = doc["runs"]
        .as_array()
        .is_some_and(|runs| runs.iter().any(|run| run["status"].as_str() == Some("running")));
    if doc["status"].as_str() == Some("paused") && !has_running_run {
        let (stop_opened, stop_out) =
            call_rpc(&app, &wid, "control", json!({ "missionID": mission_id, "action": "stop" }), true).await?;
        if let Some(mission) = stop_out.get("mission").filter(|v| v.is_object()) {
            ensure_owned(&stop_opened, mission)?;
        }
    }
    list_calendars_response(&app, &wid).await
}

async fn calendars_action(
    State(app): State<Shared>,
    Path((wid, calendar_id, action)): Path<(String, String, String)>,
) -> Result<Json<Value>, Error> {
    if !valid_id(&calendar_id, 240) || !matches!(action.as_str(), "pause" | "resume") {
        return Err(calendar_invalid_input("Invalid calendar action"));
    }
    let (mission_id, _) = resolve_calendar_mission(&app, &wid, &calendar_id).await?.ok_or_else(calendar_missing)?;
    let (opened, out) =
        call_rpc(&app, &wid, "control", json!({ "missionID": mission_id, "action": action }), true).await?;
    if let Some(mission) = out.get("mission").filter(|v| v.is_object()) {
        ensure_owned(&opened, mission)?;
    }
    list_calendars_response(&app, &wid).await
}

#[cfg(test)]
#[path = "v2_compat_tests.rs"]
mod tests;
