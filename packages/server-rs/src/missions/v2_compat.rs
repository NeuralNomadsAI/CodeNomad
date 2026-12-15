//! Temporary v2 HTTP compatibility adapter over `missions-v3` RPCs.
//! Keeps `codenomad-client` and `rune-app` working until they switch to native `/missions/v3` routes.
use super::inventory;
use super::v2_compat_calendars::{
    CAL_ID_PREFIX, calendar_view_id, canonical_schedule_content_key, fetch_live_automations, incomplete_registration,
    project_calendar_view, project_launch_when, schedules_equal,
};
use super::v2_compat_content::build_content_response;
use super::v3_rpc::{OpenedWorkspace, call_opened_rpc, call_rpc, open_workspace, valid_id};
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
    time::{SystemTime, UNIX_EPOCH},
};

/// Generated from the engine's playbooks.json by `packages/opencode-plugins/scripts/export-mission-playbooks.ts`.
pub(super) const NATIVE_PLAYBOOKS: &str = include_str!("../../contracts/mission-playbooks-native.json");
const PANEL_PAGE_LIMIT: usize = 50;
/// Piece text per panel-page response; with envelope and piece metadata this stays under 64 KiB.
const PAGE_SLICE_BYTES: usize = 48 * 1024;
const ACTOR_PAGE_LIMIT: usize = 160;
const MISSION_MAX_NODES: usize = 128; // missions-v3/schema.ts
pub(super) const JS_MAX: u64 = (1 << 53) - 1;

#[path = "v2_compat_receipts.rs"]
mod receipts;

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
    let last_run =
        doc["runs"].as_array().and_then(|runs| runs.iter().rev().find(|run| run["status"].as_str() != Some("skipped")));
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
        "paused" if doc["stopPending"] == true => ("active", "paused"),
        "paused" => {
            let has_schedules =
                doc["scheduled"] == true || doc["schedules"].as_array().is_some_and(|arr| !arr.is_empty());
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

fn actors(doc: &Value) -> impl Iterator<Item = &Value> {
    let mut seen = HashSet::new();
    std::iter::once(doc)
        .chain(doc["nodes"].as_array().into_iter().flatten())
        .filter(move |&actor| actor["sessionID"].as_str().is_some_and(|s| valid_id(s, 240) && seen.insert(s)))
}

fn actor_count(doc: &Value) -> u64 {
    actors(doc).count() as u64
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
    // The panel compares completed passes of the same Mission, even when it missed the running state.
    let finish_sequence = (status == "completed")
        .then(|| super::v2_compat_calendars::launch_count(doc))
        .filter(|count| (1..=JS_MAX).contains(count));
    map.insert("finishSequence".into(), json!(finish_sequence));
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

/// The v2 content selector only admits 2–64 lowercase ASCII key bytes.
pub(super) fn task_key(raw: &str) -> String {
    if (2..=64).contains(&raw.len())
        && raw.as_bytes()[0].is_ascii_alphanumeric()
        && raw.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'.'))
        && !(raw.len() == 64 && raw.starts_with("v3-"))
    {
        return raw.to_owned();
    }
    format!("v3-{:x}", Sha256::digest(raw.as_bytes()))[..64].to_owned()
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
    let key = task_key(node["key"].as_str().unwrap_or(&id));
    let title = truncate_utf16(node["title"].as_str().filter(|s| !s.is_empty()).unwrap_or(&key), 240);
    let blocked_by: Vec<Value> = node["blockedBy"]
        .as_array()
        .map(|arr| arr.iter().filter_map(Value::as_str).map(|s| Value::String(task_key(s))).take(24).collect())
        .unwrap_or_default();
    let role = node["role"].as_str().filter(|s| valid_id(s, 240)).unwrap_or("worker");
    let created_at = node["createdAt"].as_u64().unwrap_or(0).min(JS_MAX);
    let updated_at = node["updatedAt"].as_u64().unwrap_or(created_at).min(JS_MAX);
    let mut bodies = serde_json::Map::new();
    if let Some(brief) = node["brief"].as_str().filter(|s| !s.is_empty()) {
        bodies.insert("brief".into(), body_descriptor(brief));
    } else if let Some(descriptor) = node.get("briefDescriptor") {
        bodies.insert("brief".into(), descriptor.clone());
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
    let latest_non_late =
        recorded.iter().rev().copied().find(|rep| !super::v2_compat_content::report_is_late(rep, Some(node)));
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
    let late_reports: Vec<Value> = compact.iter().rev().find(|rep| rep["late"] == true).cloned().into_iter().collect();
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
    if let Some(rep) = task_reports.iter().rev().find(|rep| rep["late"] != true) {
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
    if doc["status"] == "paused" && doc["stopPending"] == true {
        header["root"]["stopPending"] = json!(true);
    } else {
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
    }
    if doc["stopPending"] != true && doc["status"] == "paused" && doc["gracefulPause"] == true {
        // These are candidates for the client's native activity check, independent of the control receipt.
        let mut seen = HashSet::new();
        let workers: Vec<&str> = doc["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .take(MISSION_MAX_NODES)
            .filter(|node| node["kind"] == "task" && node["status"] == "running")
            .filter_map(|node| node["sessionID"].as_str())
            .filter(|&id| {
                id != "global" && id != coord_sid && id.len() <= 240 && crate::opencode::valid_id(id) && seen.insert(id)
            })
            .collect();
        header["root"]["gracefulPause"] = json!(true);
        header["root"]["runningTaskSessionIDs"] = json!(workers);
    }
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
    // Reserve one of the three unpinned slots for the current result, even after a run of late reports.
    let mut slots: HashMap<_, _> = selected_tasks
        .iter()
        .filter_map(|task| {
            let current = task["report"]["id"].as_str().filter(|id| !report_ids.contains(id));
            Some((task["key"].as_str()?, (current, if current.is_some() { 2 } else { 3 })))
        })
        .collect();
    let selected_reports: Vec<Value> = all_reports
        .into_iter()
        .rev()
        .filter(|r| {
            let Some(id) = r["id"].as_str() else { return false };
            if report_ids.contains(id) {
                return true;
            }
            let Some((current, remaining)) = r["taskKey"].as_str().and_then(|key| slots.get_mut(key)) else {
                return false;
            };
            if *current == Some(id) {
                return true;
            }
            if *remaining == 0 {
                return false;
            }
            *remaining -= 1;
            true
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
    let request_id = raw.get("requestId").map(|_| request_id(&raw)).transpose()?;
    let digest = utf16_digest(&raw.to_string());
    let _slot = app.mission_control_slot.acquire().await.unwrap();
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
    receipts::creation(&opened, &request_id)
        .map(|(value, _)| Json(value))
        .ok_or_else(|| error(Status::NOT_FOUND, "Creation receipt not found"))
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
        let _slot = app.mission_control_slot.acquire().await.unwrap();
        let doc = call_opened_rpc(&app, &wid, &opened, "update", Value::Object(input), true).await?;
        (opened, doc)
    } else {
        call_rpc(&app, &wid, "update", Value::Object(input), true).await?
    };
    ensure_owned(&opened, &doc)?;
    Ok(Json(json!({ "mission": project_summary(&doc) })))
}

fn conflict(code: &str) -> Error {
    (Status::CONFLICT, Json(json!({ "error": "Mission operation conflict", "code": code })))
}

fn request_id(raw: &Value) -> Result<&str, Error> {
    raw.get("requestId")
        .or_else(|| raw.get("requestID"))
        .and_then(Value::as_str)
        .filter(|s| valid_id(s, 128) && *s == s.trim())
        .ok_or_else(|| error(Status::BAD_REQUEST, "Invalid Mission request ID"))
}

fn expected_revision(raw: &Value) -> Result<u64, Error> {
    raw["expectedRevision"]
        .as_u64()
        .filter(|r| (1..=JS_MAX).contains(r))
        .ok_or_else(|| error(Status::BAD_REQUEST, "Invalid Mission revision"))
}

async fn read_target(app: &App, wid: &str, mission_id: &str) -> Result<(OpenedWorkspace, Value), Error> {
    read_document(app, wid, mission_id, json!({"compact":true})).await
}

async fn read_document(
    app: &App,
    wid: &str,
    mission_id: &str,
    mut input: Value,
) -> Result<(OpenedWorkspace, Value), Error> {
    if !valid_id(mission_id, 240) {
        return Err(error(Status::BAD_REQUEST, "Invalid Mission ID"));
    }
    input["missionID"] = json!(mission_id);
    let (opened, mut out) = call_rpc(app, wid, "document", input, false).await?;
    let mut doc =
        out.get_mut("mission").map(Value::take).ok_or_else(|| error(Status::BAD_GATEWAY, "Missing Mission"))?;
    ensure_owned(&opened, &doc)?;
    if doc["id"] != mission_id {
        return Err(error(Status::BAD_GATEWAY, "Mission identity mismatch"));
    }
    if let Some(briefs) = out["briefs"].as_array() {
        let invalid = || error(Status::BAD_GATEWAY, "Invalid Mission brief descriptors");
        let nodes = doc["nodes"].as_array_mut().filter(|nodes| nodes.len() == briefs.len()).ok_or_else(invalid)?;
        for (node, descriptor) in nodes.iter_mut().zip(briefs) {
            let size = descriptor["characters"].as_u64().filter(|&n| n <= JS_MAX).ok_or_else(invalid)?;
            let digest = descriptor["digest"].as_str().filter(|s| s.len() == 43).ok_or_else(invalid)?;
            if size > 0 {
                let fields = node.as_object_mut().ok_or_else(invalid)?;
                fields.insert("briefDescriptor".into(), json!({"characters":size,"digest":digest}));
            }
        }
    }
    Ok((opened, doc))
}

fn ensure_affected(out: &Value, id: &str) -> Result<(), Error> {
    if !out["affectedIDs"].as_array().is_some_and(|ids| ids.iter().any(|v| v == id)) {
        return Err(error(Status::BAD_GATEWAY, "Mission operation unconfirmed"));
    }
    Ok(())
}

async fn delete_mission(
    State(app): State<Shared>,
    Path((wid, mission_id)): Path<(String, String)>,
    Json(raw): Json<Value>,
) -> Result<Json<Value>, Error> {
    request_id(&raw)?;
    let expected = expected_revision(&raw)?;
    let managed = raw["deleteManagedSessions"]
        .as_bool()
        .ok_or_else(|| error(Status::BAD_REQUEST, "Invalid Mission deletion options"))?;
    let _slot = app.mission_control_slot.acquire().await.unwrap();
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

fn document_revision(doc: &Value) -> Result<u64, Error> {
    doc["revision"]
        .as_u64()
        .filter(|r| (1..=JS_MAX).contains(r))
        .ok_or_else(|| error(Status::BAD_GATEWAY, "Invalid Mission revision"))
}

async fn dispatch_control(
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
        || before["sessionID"].is_string() && doc["sessionID"] != before["sessionID"]
        || !doc["revision"].as_u64().is_some_and(|r| r > revision && r <= JS_MAX)
    {
        return Err(error(Status::BAD_GATEWAY, "Mission control unconfirmed"));
    }
    Ok(out)
}

async fn control(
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
    let _slot = app.mission_control_slot.acquire().await.unwrap();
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
        (out, before_doc["sessionID"].is_null().then(|| coordinator_session_id(&before_doc)))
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

async fn recover(
    State(app): State<Shared>,
    Path((wid, mission_id)): Path<(String, String)>,
    Json(raw): Json<Value>,
) -> Result<Json<Value>, Error> {
    let expected = expected_revision(&raw)?;
    if raw["target"] != "coordinator" || raw.get("taskKey").is_some() {
        return Err(conflict("recovery-conflict"));
    }
    let _slot = app.mission_control_slot.acquire().await.unwrap();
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

async fn admission(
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

async fn tasks(
    State(app): State<Shared>,
    Path((wid, mission_id)): Path<(String, String)>,
) -> Result<Json<Value>, Error> {
    if !valid_id(&mission_id, 240) {
        return Err(error(Status::BAD_REQUEST, "Invalid Mission ID"));
    }
    let (opened, doc) = read_document(&app, &wid, &mission_id, json!({"panel":true})).await?;
    let rows = project_tasks_and_reports(&doc).0;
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

fn build_mission_header_envelope(
    project: &str,
    canonical: &str,
    dir: &str,
    mission_id: &str,
    doc: &Value,
    control: Option<Value>,
) -> Value {
    let rev = doc["revision"].as_u64().unwrap_or(1).min(JS_MAX);
    let mut header = project_map_header(doc, project, canonical, dir);
    if let Some(receipt) = control.filter(|v| v["requestID"].is_string()) {
        header["control"] = receipt;
    }
    let rows = vec![header.to_string()];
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
        let key = task_key(node["key"].as_str().unwrap_or(&id));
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
    let all_actors: Vec<Value> = actors(doc)
        .map(|actor| {
            json!({
                "sessionId": actor["sessionID"],
                "title": truncate_utf16(actor["title"].as_str().unwrap_or_default(), 240),
                "location": { "directory": dir },
                "reportOwed": false,
                "callOpen": false,
                "taskContext": Value::Null,
            })
        })
        .collect();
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
        "coverage": "unknown",
        "requests": { "state": "unknown", "items": [] },
        "activity": {
            "actors": [],
            "family": { "state": "unknown", "members": [] },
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
            let (opened, doc) = read_document(app, wid, mission_id, json!({"panel":true})).await?;
            let doc = &doc;
            Ok(match source {
                "mission" => build_mission_header_envelope(
                    &opened.project,
                    &opened.canonical,
                    &opened.dir,
                    mission_id,
                    doc,
                    receipts::control(&opened, doc).map(|(receipt, _)| receipt),
                ),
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

async fn resolve_calendar_mission(
    app: &Shared,
    wid: &str,
    calendar_id: &str,
    bound: Option<&str>,
) -> Result<Option<(OpenedWorkspace, String, Value)>, Error> {
    let (opened, mut page) = inventory::read(app, wid, "calendars", 0, bound).await?;
    let mut offset = 0;
    loop {
        offset += page.missions.len();
        for doc in page.missions {
            if is_active_calendar_doc(&doc)
                && let Some(id) = doc["id"].as_str()
                && (id == calendar_id || calendar_view_id(&doc) == Some(calendar_id))
            {
                return Ok(Some((opened, id.to_owned(), doc)));
            }
        }
        if offset == page.total {
            return Ok(None);
        }
        let (_, next) = inventory::page(app, wid, "calendars", offset).await?;
        opened.verify_fence(app, wid)?;
        if next.order != page.order || next.total != page.total || !next.missions.iter().all(|d| opened.owns_doc(d)) {
            return Err(calendar_unavailable());
        }
        page = next;
    }
}

fn calendar_unavailable() -> Error {
    (
        Status::SERVICE_UNAVAILABLE,
        Json(json!({ "error": "Mission calendar registration unavailable", "code": "calendar-unavailable" })),
    )
}

async fn list_calendars_response(app: &Shared, wid: &str, confirm: Option<&Value>) -> Result<Json<Value>, Error> {
    calendar_window(app, wid, 0, None, None, confirm).await
}

async fn calendar_window(
    app: &Shared,
    wid: &str,
    offset: usize,
    expected_order: Option<&str>,
    mission: Option<&str>,
    confirm: Option<&Value>,
) -> Result<Json<Value>, Error> {
    // A readable partial calendar cannot acknowledge creation, edits or Resume.
    // Check the mutation itself even when its row is outside the first page.
    let now = chrono::Utc::now().timestamp_millis();
    if confirm.is_some_and(|target| incomplete_registration(target, now)) {
        return Err(calendar_unavailable());
    }
    let (opened, page) = inventory::read(app, wid, "calendars", offset, mission).await?;
    if (offset > 0 && offset >= page.total) || expected_order.is_some_and(|order| order != page.order) {
        return Err(calendar_unavailable());
    }
    let mut automation_ids: HashSet<String> = HashSet::new();
    for doc in &page.missions {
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
    let mut calendars = Vec::new();
    // Launch criteria can expand during projection. Reserve room for the window and array delimiters.
    let mut bytes = 1024;
    for doc in &page.missions {
        if confirm.is_some_and(|target| target["id"] == doc["id"]) && incomplete_registration(doc, now) {
            return Err(calendar_unavailable());
        }
        let view = project_calendar_view(doc, &automations).ok_or_else(calendar_unavailable)?;
        if view["rules"].as_array().into_iter().flatten().any(|rule| rule["automationID"].is_null()) {
            return Err(calendar_unavailable());
        }
        bytes += view.to_string().len() + 1;
        if bytes > 4 * 1024 * 1024 {
            if calendars.is_empty() {
                return Err(calendar_unavailable());
            }
            break;
        }
        calendars.push(view);
    }
    let end = offset + calendars.len();
    let mut response = json!({ "calendars": calendars });
    if offset != 0 || end < page.total {
        response["window"] = json!({"order": page.order, "offset": offset, "end": end, "total": page.total});
    }
    Ok(Json(response))
}

async fn calendars_list(
    State(app): State<Shared>,
    Path(wid): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    headers: axum::http::HeaderMap,
) -> Result<Response, Error> {
    let invalid = || calendar_invalid_input("Invalid calendar window");
    let mission = headers
        .get("x-codenomad-calendar-mission")
        .map(|value| {
            URL_SAFE_NO_PAD
                .decode(value.as_bytes())
                .ok()
                .and_then(|bytes| String::from_utf8(bytes).ok())
                .filter(|id| valid_id(id, 240))
                .ok_or_else(invalid)
        })
        .transpose()?;
    let offset = query.get("offset").map(|s| s.parse::<usize>().map_err(|_| invalid())).transpose()?.unwrap_or(0);
    let order = query.get("order").map(String::as_str);
    if (offset > 0) != order.is_some() || offset > 0 && mission.is_some() {
        return Err(invalid());
    }
    let result = calendar_window(&app, &wid, offset, order, mission.as_deref(), None).await?;
    Ok(([("cache-control", "no-store")], result).into_response())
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
    let stored_has_cal_tag = cal_tag.as_deref().is_some_and(|tag| stored.iter().any(|s| s["id"].as_str() == Some(tag)));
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
        let default_dir =
            stored_doc.and_then(|d| d["projectCanonical"].as_str()).map(str::trim).filter(|s| !s.is_empty());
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
    let (opened, out) = call_rpc(
        app,
        wid,
        "control",
        json!({ "missionID": mission_id, "action": "pause", "graceful": true, "expectedRevision": doc["revision"] }),
        true,
    )
    .await?;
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
    list_calendars_response(&app, &wid, Some(&doc)).await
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
    let existing = resolve_calendar_mission(&app, &wid, &calendar_id, None).await?;
    let plan = plan_calendar_save(&calendar_id, &raw, existing.as_ref().map(|(_, id, doc)| (id.as_str(), doc)))?;
    let saved = match plan {
        CalendarSavePlan::Noop => existing.map(|(_, _, doc)| doc),
        CalendarSavePlan::Update(mut input) => {
            // The plan reuses rule identities from this inventory snapshot.
            let (opened, _, before) = existing.ok_or_else(calendar_missing)?;
            input["expectedRevision"] = json!(document_revision(&before)?);
            input["compact"] = json!(true);
            let _slot = app.mission_control_slot.acquire().await.unwrap();
            let doc = call_opened_rpc(&app, &wid, &opened, "update", input, true).await?;
            ensure_owned(&opened, &doc)?;
            Some(doc)
        }
        CalendarSavePlan::Create(create_input) => {
            let (opened, doc) = call_rpc(&app, &wid, "create", create_input, true).await?;
            ensure_owned(&opened, &doc)?;
            pause_created_calendar_if_requested(&app, &wid, &raw, &doc).await?;
            Some(doc)
        }
    };
    list_calendars_response(&app, &wid, saved.as_ref()).await
}

async fn calendars_delete(
    State(app): State<Shared>,
    Path((wid, calendar_id)): Path<(String, String)>,
) -> Result<Json<Value>, Error> {
    if !valid_id(&calendar_id, 240) {
        return Err(calendar_invalid_input("Invalid calendar ID"));
    }
    let slot = app.mission_control_slot.acquire().await.unwrap();
    let (opened, mission_id, before) =
        resolve_calendar_mission(&app, &wid, &calendar_id, None).await?.ok_or_else(calendar_missing)?;
    let expected = document_revision(&before)?;
    let mut input = json!({ "missionID": mission_id, "expectedRevision": expected, "schedules": [], "compact": true });
    // Keep the branch suspended until the revision-bound Stop. A manual
    // conversion instead releases the branch when it removes the rules.
    let stop = before["status"] == "paused"
        && before["runs"].as_array().is_some_and(|runs| runs.iter().all(|run| run["status"] != "running"));
    if stop {
        input["scheduleEnabled"] = json!(false);
    }
    let doc = call_opened_rpc(&app, &wid, &opened, "update", input, true).await?;
    ensure_owned(&opened, &doc)?;
    if doc["id"] != mission_id
        || !doc["revision"].as_u64().is_some_and(|r| r > expected && r <= JS_MAX)
        || !doc["schedules"].as_array().is_some_and(Vec::is_empty)
    {
        return Err(calendar_unavailable());
    }
    if stop {
        if doc["status"] != "paused"
            || !doc["runs"].as_array().is_some_and(|runs| runs.iter().all(|run| run["status"] != "running"))
        {
            return Err(calendar_unavailable());
        }
        dispatch_control(&app, &wid, &opened, &doc, "stop", false).await?;
    }
    drop(slot);
    list_calendars_response(&app, &wid, None).await
}

fn calendar_condition(body: &[u8]) -> Result<Option<(String, u64)>, Error> {
    if body.is_empty() {
        return Ok(None);
    }
    let invalid = || calendar_invalid_input("Invalid calendar control target");
    let raw: Value = serde_json::from_slice(body).map_err(|_| invalid())?;
    let fields = raw.as_object().ok_or_else(invalid)?;
    if fields.is_empty() {
        return Ok(None);
    }
    let id = raw["missionID"].as_str().filter(|s| valid_id(s, 240)).ok_or_else(invalid)?;
    let revision = expected_revision(&raw).map_err(|_| invalid())?;
    Ok(Some((id.to_owned(), revision)))
}

async fn calendars_action(
    State(app): State<Shared>,
    Path((wid, calendar_id, action)): Path<(String, String, String)>,
    body: axum::body::Bytes,
) -> Result<Json<Value>, Error> {
    if !valid_id(&calendar_id, 240) || !matches!(action.as_str(), "pause" | "resume") {
        return Err(calendar_invalid_input("Invalid calendar action"));
    }
    let condition = calendar_condition(&body)?;
    let _slot = app.mission_control_slot.acquire().await.unwrap();
    let bound = condition.as_ref().map(|(id, _)| id.as_str());
    let (opened, mission_id, before) = resolve_calendar_mission(&app, &wid, &calendar_id, bound)
        .await?
        .ok_or_else(|| if bound.is_some() { conflict("revision-conflict") } else { calendar_missing() })?;
    if let Some((id, revision)) = &condition
        && (mission_id != *id || before["revision"] != *revision)
    {
        return Err(conflict("revision-conflict"));
    }
    let confirmation = if action == "pause" {
        let out = dispatch_control(&app, &wid, &opened, &before, "pause", true).await?;
        let pause = json!({ "action": "pause", "graceful": true, "expectedRevision": before["revision"] });
        receipts::controlled(&opened, &out["mission"], &pause, None);
        None
    } else {
        let input = json!({ "missionID": mission_id, "action": action, "expectedRevision": before["revision"], "compact": true });
        let out = call_opened_rpc(&app, &wid, &opened, "control", input, true).await?;
        let resumed = &out["mission"];
        ensure_owned(&opened, resumed)?;
        ensure_affected(&out, &mission_id)?;
        // The Mission step can already have resumed the pass at this revision.
        if resumed["id"] != mission_id || !matches!(resumed["status"].as_str(), Some("running" | "idle")) {
            return Err(calendar_unavailable());
        }
        Some(out)
    };
    drop(_slot);
    let confirm = confirmation.as_ref().map(|out| &out["mission"]);
    let target = calendar_window(&app, &wid, 0, None, Some(&mission_id), confirm).await?;
    if !target["calendars"].as_array().is_some_and(|rows| {
        rows.iter().any(|row| row["missionID"] == mission_id && row["paused"] == (action == "pause"))
    }) {
        return Err(calendar_unavailable());
    }
    if condition.is_some() {
        return Ok(target);
    }
    list_calendars_response(&app, &wid, confirm).await
}

#[cfg(test)]
#[path = "v2_compat_tests.rs"]
mod tests;
