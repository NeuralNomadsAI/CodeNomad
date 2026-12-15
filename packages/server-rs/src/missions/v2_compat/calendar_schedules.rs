//! Bidirectional mapping between v2 `launch.when` criteria and v3 Mission schedule rules.
use super::super::v2_compat_calendars::{CAL_ID_PREFIX, canonical_schedule_content_key, schedules_equal};
use super::calendars::calendar_unsupported_event;
use crate::Error;
use serde_json::{Value, json};
use std::collections::HashSet;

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

pub(in super::super) fn rebuild_schedules_from_launch_when(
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

pub(super) enum CalendarSchedulesUpdate {
    None,
    Unchanged,
    Replace(Value),
}

pub(super) fn extract_calendar_schedules(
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
