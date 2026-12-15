//! Bounded 64 KiB cursor-paginated `POST /api/workspaces/{id}/missions/panel-page` envelopes.
//! Active consumers: `crates/codenomad-client/src/missions/{directory,detail,task_marks,activity,control_fields}.rs`,
//! `packages/rune-app/src/missions/`, `scripts/rune/web-missions.mjs`, and `scripts/test-native-scale.mjs`.
use super::super::inventory;
use super::super::v3_rpc::{open_workspace, valid_id};
use super::projection::{
    actors, coordinator_session_id, map_node_status, map_status_and_run_state, project_map_header, project_summary,
    project_task_window, task_key,
};
use super::{
    ACTOR_PAGE_LIMIT, JS_MAX, PAGE_SLICE_BYTES, PANEL_PAGE_LIMIT, read_document, receipts, rows_digest, truncate_utf16,
};
use crate::{App, Error, Shared, error};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode as Status,
};
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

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
pub(super) fn paginate(envelope: &mut Value, cursor: Option<&Value>) {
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

pub(super) fn build_list_page_envelope(source: &str, project: &str, all_rows: &[String], req: &Value) -> Value {
    let start = req["window"]["offset"].as_u64().unwrap_or(0).min(all_rows.len() as u64) as usize;
    let end = (start + PANEL_PAGE_LIMIT).min(all_rows.len());
    list_window(source, project, &all_rows[start..end], all_rows.len(), &rows_digest(all_rows), req)
}

pub(super) fn list_window(
    source: &str,
    project: &str,
    slice: &[String],
    total: usize,
    order: &str,
    req: &Value,
) -> Value {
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

pub(super) fn build_mission_header_envelope(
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

pub(super) fn build_tasks_envelope(project: &str, mission_id: &str, doc: &Value, task_req: &Value) -> Value {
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

pub(super) fn build_activity_envelope(project: &str, dir: &str, mission_id: &str, doc: &Value, req: &Value) -> Value {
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

pub(super) async fn panel_page(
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
