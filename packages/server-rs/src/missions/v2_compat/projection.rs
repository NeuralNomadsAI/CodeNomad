//! Projections from v3 Mission documents into the v2 summary, header, task, and report shapes.
use super::super::v2_compat_calendars::{launch_count, project_launch_when};
use super::super::v2_compat_content::{node_result, report_field, report_is_late, resolve_task_reports_json};
use super::super::v3_rpc::valid_id;
use super::{JS_MAX, MISSION_MAX_NODES, PANEL_PAGE_LIMIT, rows_digest, truncate_utf16, utf16_digest};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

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

pub(super) fn map_status_and_run_state(doc: &Value) -> (&'static str, &'static str) {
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

pub(in super::super) fn map_node_status(v3_status: &str) -> &'static str {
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

pub(in super::super) fn normalize_template(raw: Option<&str>) -> &'static str {
    match raw.unwrap_or("custom") {
        "debug" => "debug",
        "wayfinder" => "wayfinder",
        "delivery" => "delivery",
        "compare" => "compare",
        _ => "custom",
    }
}

pub(super) fn coordinator_session_id(doc: &Value) -> String {
    if let Some(sid) = doc["sessionID"].as_str().filter(|s| valid_id(s, 240)) {
        return sid.to_owned();
    }
    let id = doc["id"].as_str().filter(|s| !s.is_empty()).unwrap_or("draft");
    truncate_utf16(&format!("pending:{id}"), 240)
}

pub(super) fn actors(doc: &Value) -> impl Iterator<Item = &Value> {
    let mut seen = HashSet::new();
    std::iter::once(doc)
        .chain(doc["nodes"].as_array().into_iter().flatten().filter(|node| node["retired"] != true))
        .filter(move |&actor| actor["sessionID"].as_str().is_some_and(|s| valid_id(s, 240) && seen.insert(s)))
}

pub(super) fn actor_count(doc: &Value) -> u64 {
    actors(doc).count() as u64
}

pub(super) fn project_summary(doc: &Value) -> Value {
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
    let finish_sequence =
        (status == "completed").then(|| launch_count(doc)).filter(|count| (1..=JS_MAX).contains(count));
    map.insert("finishSequence".into(), json!(finish_sequence));
    let active_count = nodes.iter().filter(|node| node["retired"] != true).count() as u64;
    map.insert("taskCount".into(), json!(doc["taskCount"].as_u64().unwrap_or(active_count)));
    Value::Object(map)
}

pub(super) fn project_created_mission(doc: &Value, project: &str, canonical: &str, dir: &str) -> Value {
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

pub(super) fn body_descriptor(text: &str) -> Value {
    json!({
        "characters": text.encode_utf16().count() as u64,
        "digest": utf16_digest(text),
    })
}

/// The v2 content selector only admits 2–64 lowercase ASCII key bytes.
pub(in super::super) fn task_key(raw: &str) -> String {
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
    }
    let first = reports.len();
    for rep in recorded {
        let summary = rep["summary"].as_str().unwrap_or_default();
        let mut fields = serde_json::Map::new();
        for field in ["summary", "evidence", "next", "artifact"] {
            if let Some((text, _)) = report_field(rep, field) {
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
        if report_is_late(rep, Some(node)) {
            projected["late"] = json!(true);
        }
        reports.push(projected);
    }
    let latest_non_late = recorded.iter().rev().copied().find(|rep| !report_is_late(rep, Some(node)));
    if let Some((summary_text, outcome)) = node_result(node, latest_non_late) {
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

pub(super) fn project_tasks_and_reports(
    doc: &Value,
) -> (Vec<Value>, Vec<Value>, serde_json::Map<String, Value>, String) {
    let nodes: Vec<&Value> =
        doc["nodes"].as_array().into_iter().flatten().filter(|node| node["retired"] != true).collect();
    let coord_sid = coordinator_session_id(doc);
    let mut dep_counts: HashMap<&str, u64> = HashMap::new();
    for node in &nodes {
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
    for (index, node) in nodes.iter().copied().enumerate() {
        let key = node["key"].as_str().unwrap_or_default();
        let dependents = dep_counts.get(key).copied().unwrap_or(0).min(nodes.len() as u64);
        let recorded = by_task.get(key).map(Vec::as_slice).unwrap_or_default();
        let (mut task, status) = project_task_with_context(node, index, dependents, &coord_sid, &mut reports, recorded);
        if task["reportCount"].as_u64().unwrap_or(0) > 3
            && let Some(history) = resolve_task_reports_json(doc, key)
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

pub(super) fn project_map_header(doc: &Value, project: &str, canonical: &str, dir: &str) -> Value {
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
    if let Some(choices) = doc.get("profileChoices").filter(|v| v.is_object()) {
        header["root"]["profileChoices"] = choices.clone();
    }
    for key in ["coordinatorDedicated", "coordinatorSyncPending"] {
        if let Some(flag) = doc.get(key).and_then(Value::as_bool) {
            header["root"][key] = json!(flag);
        }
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
            .filter(|node| node["retired"] != true)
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

pub(super) fn project_task_window(doc: &Value, task_req: &Value) -> Option<Value> {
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
