//! Projection of v3 Mission/task/report bodies into the v2 `ContentEnvelope` + `ContentSlice`
//! wire contract expected by `crates/codenomad-client/src/missions/content.rs`.
use super::v2_compat::{JS_MAX, map_node_status, task_key as projected_key, truncate_utf16, utf16_digest};
use super::v3_rpc::valid_id;
use serde_json::{Value, json};
use std::collections::HashMap;

const CONTENT_SLICE_LIMIT: u64 = 32_768;

fn slice_utf16(text: &str, offset: u64, limit: u64) -> Option<(String, u64, Option<u64>)> {
    let total = text.encode_utf16().count() as u64;
    if total > JS_MAX || offset > total || (offset == total && total > 0) {
        return None;
    }
    let mut pos = 0u64;
    let mut out = String::new();
    let mut taken = 0u64;
    for ch in text.chars() {
        let len = ch.len_utf16() as u64;
        if pos < offset {
            if pos + len > offset {
                return None;
            }
            pos += len;
            continue;
        }
        if taken > 0 && taken + len > limit {
            break;
        }
        out.push(ch);
        taken += len;
        pos += len;
        if taken >= limit {
            break;
        }
    }
    let end = offset + taken;
    let next = (end < total).then_some(end);
    Some((out, total, next))
}

fn node_report_id(node: &Value, index: usize) -> String {
    let id =
        node["id"].as_str().filter(|s| valid_id(s, 240)).map(str::to_owned).unwrap_or_else(|| format!("node-{index}"));
    truncate_utf16(&format!("rep-{id}"), 240)
}

pub(super) fn report_is_late(rep: &Value, node: Option<&Value>) -> bool {
    if let Some(late) = rep["late"].as_bool() {
        return late;
    }
    let Some(node) = node else { return false };
    node["status"].as_str() == Some("cancelled")
        && rep["createdAt"].as_u64().unwrap_or(0) > node["updatedAt"].as_u64().unwrap_or(0)
}

/// A task update can write a new result directly, without appending a report.
pub(super) fn node_result<'a>(node: &'a Value, latest: Option<&Value>) -> Option<(&'a str, &'static str)> {
    let summary = node["summary"].as_str().filter(|s| !s.is_empty())?;
    let written_status = node["summaryStatus"].as_str();
    let outcome = match map_node_status(written_status.or_else(|| node["status"].as_str()).unwrap_or("ready")) {
        "failed" => "failed",
        "needs-input" => "blocked",
        "dispatching" => "progress",
        _ => "completed",
    };
    if let Some(rep) = latest {
        let updated = node["updatedAt"].as_u64().unwrap_or(0);
        // A status-only transition retains the previous report text on the node.
        if updated < rep["createdAt"].as_u64().unwrap_or(0)
            || (rep["summary"] == summary && (written_status.is_none() || rep["outcome"] == outcome))
        {
            return None;
        }
    }
    Some((summary, outcome))
}

pub(super) fn resolve_task_reports_json(doc: &Value, task_key: &str) -> Option<String> {
    let mut items = task_results(doc, task_key);
    for item in items.iter_mut().filter_map(Value::as_object_mut) {
        item.remove("sessionID");
    }
    if items.is_empty() { None } else { serde_json::to_string(&items).ok() }
}

/// The reports of a step, the oldest first, then a result written directly on it.
pub(super) fn task_results(doc: &Value, task_key: &str) -> Vec<Value> {
    let node = doc["nodes"].as_array().and_then(|nodes| nodes.iter().find(|n| n["key"].as_str() == Some(task_key)));
    let display_key = projected_key(task_key);
    let mut items: Vec<Value> = Vec::new();
    if let Some(reports) = doc["reports"].as_array() {
        for rep in reports {
            let rep_key = rep["nodeKey"].as_str().or_else(|| rep["taskKey"].as_str());
            if rep_key != Some(task_key) {
                continue;
            }
            let id = rep["id"].as_str().filter(|s| !s.is_empty()).unwrap_or("rep");
            let outcome = match rep["outcome"].as_str().unwrap_or("completed") {
                "progress" => "progress",
                "failed" => "failed",
                "blocked" => "blocked",
                _ => "completed",
            };
            let created_at = rep["createdAt"].as_u64().unwrap_or(0).min(JS_MAX);
            let late = report_is_late(rep, node);
            items.push(json!({
                "id": truncate_utf16(id, 240),
                "sessionID": rep["sessionID"],
                "taskKey": display_key,
                "outcome": outcome,
                "late": late,
                "createdAt": created_at,
                "summary": rep["summary"].as_str().unwrap_or_default(),
                "evidence": rep["evidence"].as_array().cloned().unwrap_or_default(),
                "next": rep["next"].as_array().cloned().unwrap_or_default(),
                "artifact": rep.get("artifact").cloned().unwrap_or(Value::Null),
            }));
        }
    }
    if let Some(nodes) = doc["nodes"].as_array() {
        for (index, node) in nodes.iter().enumerate() {
            if node["key"].as_str() != Some(task_key) {
                continue;
            }
            let latest_non_late = items.iter().rev().find(|rep| rep["late"] != true);
            if let Some((summary, outcome)) = node_result(node, latest_non_late) {
                let updated_at =
                    node["updatedAt"].as_u64().or_else(|| node["createdAt"].as_u64()).unwrap_or(0).min(JS_MAX);
                items.push(json!({
                    "id": node_report_id(node, index),
                    "sessionID": node["sessionID"],
                    "taskKey": display_key,
                    "outcome": outcome,
                    "late": false,
                    "createdAt": updated_at,
                    "summary": summary,
                    "evidence": [],
                    "next": [],
                    "artifact": Value::Null,
                }));
            }
        }
    }
    items
}

pub(super) fn report_field(rep: &Value, field: &str) -> Option<(String, bool)> {
    match field {
        "summary" | "brief" | "assignment" => {
            rep[field].as_str().filter(|s| !s.is_empty()).map(|s| (s.to_owned(), false))
        }
        "evidence" | "next" => rep[field].as_array().map(|_| (rep[field].to_string(), true)),
        "artifact" if !rep[field].is_null() => Some((rep[field].to_string(), true)),
        _ => None,
    }
}

pub(super) fn resolve_body(
    doc: &Value,
    kind: &str,
    field: &str,
    task_key: Option<&str>,
    report_id: Option<&str>,
) -> Option<(String, bool)> {
    match kind {
        "mission" => match field {
            "objective" => doc["objective"].as_str().filter(|s| !s.is_empty()).map(|s| (s.to_owned(), false)),
            "notes" => doc["notes"].as_str().filter(|s| !s.is_empty()).map(|s| (s.to_owned(), false)),
            "summary" => doc["summary"].as_str().filter(|s| !s.is_empty()).map(|s| (s.to_owned(), false)),
            _ => None,
        },
        "task" => {
            let key = task_key.filter(|s| !s.is_empty())?;
            let node = doc["nodes"]
                .as_array()?
                .iter()
                .find(|node| node["key"].as_str().is_some_and(|raw| projected_key(raw) == key))?;
            match field {
                "brief" | "assignment" => node[field].as_str().filter(|s| !s.is_empty()).map(|s| (s.to_owned(), false)),
                "reports" => resolve_task_reports_json(doc, node["key"].as_str()?).map(|s| (s, true)),
                _ => None,
            }
        }
        "report" => {
            let rid = report_id.filter(|s| !s.is_empty())?;
            if let Some(rep) =
                doc["reports"].as_array().and_then(|arr| arr.iter().find(|r| r["id"].as_str() == Some(rid)))
            {
                return report_field(rep, field);
            }
            if field == "summary"
                && let Some(nodes) = doc["nodes"].as_array()
            {
                for (index, node) in nodes.iter().enumerate() {
                    if node_report_id(node, index) == rid {
                        return node["summary"].as_str().filter(|s| !s.is_empty()).map(|s| (s.to_owned(), false));
                    }
                }
            }
            None
        }
        _ => None,
    }
}

fn refused_envelope(project: &str, mission_id: &str, revision: u64, refusal: &str) -> Value {
    json!({
        "available": true,
        "version": 1,
        "projectID": project,
        "missionID": mission_id,
        "revision": revision,
        "refused": refusal,
    })
}

pub(super) fn build_content_response(
    project: &str,
    mission_id: &str,
    doc: &Value,
    query: &HashMap<String, String>,
) -> Value {
    let revision = doc["revision"].as_u64().unwrap_or(1).min(JS_MAX);
    let kind = query.get("kind").map(String::as_str).unwrap_or("mission");
    let field = query.get("field").map(String::as_str).unwrap_or("objective");
    let task_key = (kind == "task").then(|| query.get("taskKey").map(String::as_str)).flatten();
    let report_id = (kind == "report").then(|| query.get("reportId").map(String::as_str)).flatten();
    let change = (kind == "change").then(|| query.get("change").and_then(|s| s.parse::<u64>().ok())).flatten();
    let offset = query.get("offset").and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let expected_digest = query.get("digest").map(String::as_str).filter(|s| !s.is_empty());

    let Some((full_text, is_json)) = resolve_body(doc, kind, field, task_key, report_id) else {
        return refused_envelope(project, mission_id, revision, "content-not-found");
    };
    let digest = utf16_digest(&full_text);
    if expected_digest.is_some_and(|want| want != digest) {
        return refused_envelope(project, mission_id, revision, "content-changed");
    }
    let Some((text, characters, next)) = slice_utf16(&full_text, offset, CONTENT_SLICE_LIMIT) else {
        return refused_envelope(project, mission_id, revision, "content-changed");
    };

    json!({
        "available": true,
        "version": 1,
        "projectID": project,
        "missionID": mission_id,
        "revision": revision,
        "content": {
            "kind": kind,
            "field": field,
            "taskKey": task_key,
            "reportId": report_id,
            "change": change,
            "digest": digest,
            "offset": offset,
            "characters": characters,
            "json": is_json,
            "text": text,
            "next": next,
        },
    })
}
