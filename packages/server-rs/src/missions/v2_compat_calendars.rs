//! Projection of v3 scheduled Missions into the v2 `CalendarView` wire contract,
//! enriched with live OpenCode Automation schedules (`nextDueAt`, `runCount`, `lastRunAt`).
use super::v2_compat::{JS_MAX, normalize_template, rebuild_schedules_from_launch_when, truncate_utf16};
use super::v3_rpc::{OpenedWorkspace, valid_id};
use crate::{App, opencode, worktrees::fence};
use axum::http::Method;
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    time::Duration,
};

pub(super) const CAL_ID_PREFIX: &str = "cal:";
const AUTOMATION_LIST_TIMEOUT: Duration = Duration::from_secs(5);
const AUTOMATION_LIST_MAX: usize = 4 * 1024 * 1024;
const CALENDAR_HISTORY_MAX: usize = 20;
const CALENDAR_LIMIT: usize = 8;
const LAUNCH_CRITERIA_MAX: usize = CALENDAR_LIMIT * 2;
const FILES_CHANGED_MAX: usize = 128;

#[path = "calendar_criteria.rs"]
mod criteria;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct AutomationLive {
    pub tz: Option<String>,
    pub next_due_at: Option<u64>,
    pub last_run_at: Option<u64>,
    pub last_outcome: Option<String>,
    pub run_count: u64,
}

fn calendar_id_valid(value: &str) -> bool {
    (3..=100).contains(&value.len())
        && value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

pub(super) fn calendar_view_id(doc: &Value) -> Option<&str> {
    let mission_id = doc["id"].as_str().filter(|s| valid_id(s, 240))?;
    let tagged = doc["schedules"].as_array().and_then(|arr| {
        arr.iter()
            .filter_map(|s| s["id"].as_str())
            .filter_map(|s| s.strip_prefix(CAL_ID_PREFIX))
            .find(|s| calendar_id_valid(s))
    });
    tagged.or_else(|| calendar_id_valid(mission_id).then_some(mission_id))
}

fn epoch_ms_u64(value: Option<&Value>) -> Option<u64> {
    let value = value?;
    if let Some(n) = value.as_u64() {
        return Some(n.min(JS_MAX));
    }
    if let Some(f) = value.as_f64() {
        return (f.is_finite() && f >= 0.0).then(|| (f as u64).min(JS_MAX));
    }
    let text = value.as_str().filter(|s| !s.is_empty())?;
    let dt = chrono::DateTime::parse_from_rfc3339(text).ok()?;
    let ms = dt.timestamp_millis();
    (ms >= 0).then(|| (ms as u64).min(JS_MAX))
}

pub(super) async fn fetch_live_automations(
    app: &App,
    opened: &OpenedWorkspace,
    wanted_ids: &HashSet<String>,
) -> HashMap<String, AutomationLive> {
    if wanted_ids.is_empty() {
        return HashMap::new();
    }
    let Ok(mut url) = opened.endpoint.url.join("/api/experimental/automation") else {
        return HashMap::new();
    };
    url.query_pairs_mut().append_pair("directory", &opened.dir);
    let encoded_dir =
        percent_encoding::utf8_percent_encode(&opened.dir, percent_encoding::NON_ALPHANUMERIC).to_string();
    let Ok(response) = app
        .native
        .client
        .request(Method::GET, url)
        .basic_auth("opencode", Some(&opened.endpoint.password))
        .header("x-opencode-directory", encoded_dir)
        .timeout(AUTOMATION_LIST_TIMEOUT)
        .send()
        .await
    else {
        return HashMap::new();
    };
    if !response.status().is_success() {
        return HashMap::new();
    }
    let Ok(body) = opencode::read_json(response, AUTOMATION_LIST_MAX).await else {
        return HashMap::new();
    };
    let Some(rows) = body["data"].as_array() else {
        return HashMap::new();
    };
    let mut map = HashMap::with_capacity(wanted_ids.len());
    for row in rows {
        // OpenCode up to 2.4 owned this folder's Automations as `global` when it had no Git commit.
        let owner = row["projectID"].as_str();
        let ours = owner == Some(opened.project.as_str())
            || owner == Some("global")
                && row["directory"]
                    .as_str()
                    .is_some_and(|dir| fence::contains(&fence::normalize(&opened.canonical), &fence::normalize(dir)));
        if !ours {
            continue;
        }
        let Some(id) = row["id"].as_str().filter(|id| wanted_ids.contains(*id)) else {
            continue;
        };
        let active = row["status"].as_str() == Some("active");
        let live = AutomationLive {
            tz: row["tz"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned),
            next_due_at: active.then(|| epoch_ms_u64(row.get("nextDueAt"))).flatten(),
            last_run_at: epoch_ms_u64(row.get("lastRunAt")),
            last_outcome: row["lastOutcome"].as_str().filter(|s| !s.is_empty()).map(str::to_owned),
            run_count: row["runCount"].as_u64().unwrap_or(0).min(JS_MAX),
        };
        map.insert(id.to_owned(), live);
    }
    map
}

fn project_condition(cond: &Value, default_directory: Option<&str>) -> Option<(String, Value)> {
    let kind = cond["kind"].as_str()?;
    match kind {
        "files-changed" => {
            let raw_paths = cond["paths"].as_array()?;
            let mut paths = Vec::with_capacity(raw_paths.len());
            for item in raw_paths {
                let p = item.as_str().map(str::trim)?;
                let valid = !p.is_empty()
                    && p.encode_utf16().count() <= 4096
                    && !p.contains('\\')
                    && !p.contains(':')
                    && !p.bytes().any(|b| b < 0x20 || b == 0x7f)
                    && p.split('/').all(|part| !part.is_empty() && part != "." && part != "..");
                if !valid {
                    return None;
                }
                paths.push(p.to_owned());
            }
            if paths.is_empty() || paths.len() > FILES_CHANGED_MAX {
                return None;
            }
            let mut sorted = paths.clone();
            sorted.sort_unstable();
            sorted.dedup();
            if sorted.len() != paths.len() {
                return None;
            }
            Some((format!("files-changed:{}", sorted.join("\0")), json!({ "kind": "files-changed", "paths": paths })))
        }
        "branch-commits" => {
            let git_ref = cond["ref"].as_str().map(str::trim).filter(|r| r.starts_with("refs/heads/"))?;
            let dir = cond["directory"].as_str().map(str::trim).filter(|s| !s.is_empty()).or(default_directory)?;
            let value = json!({ "kind": "branch-commits", "directory": dir, "ref": git_ref });
            Some((value.to_string(), value))
        }
        "remote-branch-commits" => {
            let provider = cond["provider"].as_str().filter(|p| matches!(*p, "github" | "gitlab" | "gitea"))?;
            let host = cond["host"].as_str().map(str::trim).filter(|s| !s.is_empty())?;
            let repo = cond["repository"].as_str().map(str::trim).filter(|s| !s.is_empty())?;
            let git_ref = cond["ref"].as_str().map(str::trim).filter(|r| r.starts_with("refs/heads/"))?;
            let value = json!({
                "kind": "remote-branch-commits",
                "provider": provider,
                "host": host,
                "repository": repo,
                "ref": git_ref,
            });
            Some((value.to_string(), value))
        }
        "repository-activity" => {
            let provider = cond["provider"].as_str().filter(|p| matches!(*p, "github" | "gitlab" | "gitea"))?;
            let host = cond["host"].as_str().map(str::trim).filter(|s| !s.is_empty())?;
            let repo = cond["repository"].as_str().map(str::trim).filter(|s| !s.is_empty())?;
            let event = match cond["event"].as_str() {
                Some("pull-request-opened" | "pull-request-created") => "pull-request-created",
                Some("pull-request-merged") => "pull-request-merged",
                Some("issue-created") => "issue-created",
                _ => return None,
            };
            let author = cond["author"].as_str().map(str::trim).filter(|s| !s.is_empty());
            let mut obj = Map::new();
            obj.insert("kind".into(), json!("repository-activity"));
            obj.insert("provider".into(), json!(provider));
            obj.insert("host".into(), json!(host));
            obj.insert("repository".into(), json!(repo));
            obj.insert("event".into(), json!(event));
            if let Some(a) = author {
                obj.insert("author".into(), json!(a));
            }
            let norm_author = author.map(|a| a.trim_start_matches('@').to_ascii_lowercase()).unwrap_or_default();
            let key = format!("repository-activity:{provider}\0{host}\0{repo}\0{event}\0{norm_author}");
            Some((key, Value::Object(obj)))
        }
        "github-security-alert" => {
            let repo = cond["repository"].as_str().map(str::trim).filter(|s| s.contains('/'))?;
            let key = format!("github-security-alert:{}", repo.to_ascii_lowercase());
            Some((key, json!({ "kind": "github-security-alert", "repository": repo })))
        }
        "github-pull-request" | "github-issue" => {
            let repo = cond["repository"].as_str().map(str::trim).filter(|s| s.contains('/'))?;
            let author = cond["author"].as_str().map(str::trim).filter(|s| !s.is_empty());
            let mut obj = Map::new();
            obj.insert("kind".into(), json!(kind));
            obj.insert("repository".into(), json!(repo));
            if let Some(a) = author {
                obj.insert("author".into(), json!(a));
            }
            let norm_author = author.map(|a| a.trim_start_matches('@').to_ascii_lowercase()).unwrap_or_default();
            let key = format!("{kind}:{}\0{norm_author}", repo.to_ascii_lowercase());
            Some((key, Value::Object(obj)))
        }
        "github-notification" => {
            let repo = cond["repository"].as_str().map(str::trim).filter(|s| !s.is_empty());
            let mut obj = Map::new();
            obj.insert("kind".into(), json!("github-notification"));
            if let Some(r) = repo {
                obj.insert("repository".into(), json!(r));
            }
            let key = format!("github-notification:{}", repo.map(str::to_ascii_lowercase).unwrap_or_default());
            Some((key, Value::Object(obj)))
        }
        _ => None,
    }
}

fn collapse_whitespace(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn canonical_trigger(trigger: &Value) -> Option<Value> {
    let obj = trigger.as_object()?;
    let mut out = BTreeMap::new();
    for (k, v) in obj {
        if v.is_null() {
            continue;
        }
        out.insert(k.clone(), v.clone());
    }
    match out.get("type").and_then(Value::as_str) {
        Some("cron") => {
            let expr = out.get("cron").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())?;
            out.insert("cron".into(), json!(collapse_whitespace(expr)));
            let tz = out.get("tz").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).unwrap_or("UTC");
            out.insert("tz".into(), json!(tz));
        }
        Some("every") => {
            let every = out.get("every").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())?;
            out.insert("every".into(), json!(collapse_whitespace(every)));
            if let Some(tz) = out.get("tz").and_then(Value::as_str) {
                let trimmed = tz.trim();
                if trimmed.is_empty() {
                    out.remove("tz");
                } else {
                    out.insert("tz".into(), json!(trimmed));
                }
            }
        }
        _ => {}
    }
    Some(Value::Object(out.into_iter().collect()))
}

fn canonical_condition(cond: &Value, default_directory: Option<&str>) -> Option<String> {
    let obj = cond.as_object()?;
    let mut out = BTreeMap::new();
    for (k, v) in obj {
        if v.is_null() {
            continue;
        }
        let normalized = match v {
            Value::String(s) if k == "directory" => {
                if s.trim().is_empty() {
                    continue;
                }
                Value::String(s.clone())
            }
            Value::String(s) => {
                let t = s.trim();
                if t.is_empty() && matches!(k.as_str(), "author" | "repository") {
                    continue;
                }
                Value::String(t.to_owned())
            }
            other => other.clone(),
        };
        out.insert(k.clone(), normalized);
    }
    if out.get("kind").and_then(Value::as_str) == Some("branch-commits")
        && !out.contains_key("directory")
        && let Some(dir) = default_directory.filter(|s| !s.trim().is_empty())
    {
        out.insert("directory".into(), json!(dir));
    }
    serde_json::to_string(&out).ok()
}

fn canonical_schedule_key(sched: &Value, default_directory: Option<&str>, include_identity: bool) -> Option<String> {
    let obj = sched.as_object()?;
    let mut out = BTreeMap::new();
    for (k, v) in obj {
        if v.is_null()
            || matches!(
                k.as_str(),
                "automationID" | "checkpoints" | "lastTickAt" | "lastRunID" | "lastOutcome"
            )
            || (!include_identity && matches!(k.as_str(), "id" | "name"))
        {
            continue;
        }
        match k.as_str() {
            "trigger" => {
                out.insert("trigger".into(), canonical_trigger(v)?);
            }
            "conditions" => {
                let arr = v.as_array()?;
                if !arr.is_empty() {
                    let mut conds: Vec<String> = arr
                        .iter()
                        .map(|c| canonical_condition(c, default_directory))
                        .collect::<Option<Vec<_>>>()?;
                    conds.sort_unstable();
                    out.insert("conditions".into(), json!(conds));
                }
            }
            _ => {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    serde_json::to_string(&out).ok()
}

pub(super) fn canonical_schedule_content_key(sched: &Value, default_directory: Option<&str>) -> Option<String> {
    canonical_schedule_key(sched, default_directory, false)
}

pub(super) fn schedules_equal(
    stored: &[Value],
    rebuilt: &[Value],
    default_directory: Option<&str>,
    preserve_order: bool,
) -> bool {
    if stored.len() != rebuilt.len() || stored.is_empty() {
        return false;
    }
    let Some(mut stored_keys) = stored
        .iter()
        .map(|s| canonical_schedule_key(s, default_directory, true))
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    let Some(mut rebuilt_keys) = rebuilt
        .iter()
        .map(|s| canonical_schedule_key(s, default_directory, true))
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    if !preserve_order {
        stored_keys.sort_unstable();
        rebuilt_keys.sort_unstable();
    }
    stored_keys == rebuilt_keys
}

pub(super) fn project_launch_when(schedules: &[Value], default_directory: Option<&str>) -> Option<Vec<Value>> {
    let mut cron_items: Vec<Value> = Vec::new();
    let mut cron_keys: HashSet<String> = HashSet::new();
    let mut event_items: Vec<Value> = Vec::new();
    let mut event_keys: HashSet<String> = HashSet::new();
    let mut saw_cron = false;
    let mut saw_event_poll = false;

    for sched in schedules {
        let trigger = sched.get("trigger").filter(|v| v.is_object())?;
        let conditions = sched["conditions"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        match trigger["type"].as_str() {
            Some("cron") => {
                saw_cron = true;
                let expr = trigger["cron"].as_str().map(str::trim).filter(|s| !s.is_empty())?;
                let tz = trigger["tz"].as_str().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("UTC");
                let collapsed = collapse_whitespace(expr);
                let key = format!("cron:{collapsed}\0{tz}");
                if cron_keys.insert(key) {
                    cron_items.push(json!({ "kind": "cron", "expression": collapsed, "zone": tz }));
                }
                for cond in conditions {
                    let (key, mapped) = project_condition(cond, default_directory)?;
                    if event_keys.insert(key) {
                        event_items.push(mapped);
                    }
                }
            }
            Some("at") if conditions.is_empty() => {
                saw_cron = true;
                let at = trigger["at"].as_str().map(str::trim).filter(|s| !s.is_empty())?;
                let tz = trigger["tz"].as_str().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("UTC");
                if cron_keys.insert(format!("at:{at}\0{tz}")) {
                    cron_items.push(json!({ "kind": "at", "at": at, "zone": tz }));
                }
            }
            Some("every") if !conditions.is_empty() => {
                saw_event_poll = true;
                for cond in conditions {
                    let (key, mapped) = project_condition(cond, default_directory)?;
                    if event_keys.insert(key) {
                        event_items.push(mapped);
                    }
                }
            }
            _ => return None,
        }
    }

    if saw_cron && saw_event_poll {
        return None;
    }
    let total = cron_items.len() + event_items.len();
    let principals = cron_items.len() + usize::from(!saw_cron && !event_items.is_empty());
    if total == 0 || total > LAUNCH_CRITERIA_MAX || event_items.len() > CALENDAR_LIMIT || principals > CALENDAR_LIMIT {
        return None;
    }
    let mut when = cron_items;
    when.extend(event_items);
    // An opaque policy makes the client display rules instead of launch.when.
    // Only a decodable plan can carry a missing registration on its own.
    if !when.iter().all(criteria::decodable) {
        return None;
    }
    let rebuilt = rebuild_schedules_from_launch_when(&when, None, Some(schedules), default_directory);
    if !schedules_equal(schedules, &rebuilt, default_directory, false) {
        return None;
    }
    Some(when)
}

pub(super) fn launch_count(doc: &Value) -> u64 {
    doc["launches"]
        .as_u64()
        .unwrap_or_else(|| {
            doc["runs"].as_array().into_iter().flatten().filter(|run| run["status"] != "skipped").count() as u64
        })
        .min(JS_MAX)
}

fn project_last_state(
    doc: &Value,
    mission_id: &str,
    schedules: &[Value],
    automations: &HashMap<String, AutomationLive>,
) -> Option<Value> {
    let runs = doc["runs"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let launches = launch_count(doc);
    let mut history_all: Vec<Value> = Vec::new();
    let mut latest_run_at: Option<u64> = None;
    for run in runs {
        let at = epoch_ms_u64(run.get("endedAt")).or_else(|| epoch_ms_u64(run.get("startedAt")));
        if let Some(ts) = at {
            latest_run_at = Some(latest_run_at.map_or(ts, |prev| prev.max(ts)));
        }
        let status = run["status"].as_str();
        if let (Some(ts), Some(outcome)) = (at, status)
            && matches!(
                outcome,
                "completed" | "failed" | "stopped" | "interrupted" | "ended-without-report" | "not-started"
            )
        {
            history_all.push(json!({ "at": ts, "outcome": outcome }));
        }
    }
    let skip = history_all.len().saturating_sub(CALENDAR_HISTORY_MAX);
    let history: Vec<Value> = history_all.into_iter().skip(skip).collect();

    let mut latest_tick_at: Option<u64> = None;
    let mut latest_tick_outcome: Option<&str> = None;
    for sched in schedules {
        let live = sched["automationID"].as_str().and_then(|id| automations.get(id));
        let tick_at = epoch_ms_u64(sched.get("lastTickAt")).or_else(|| live.and_then(|a| a.last_run_at));
        if let Some(ts) = tick_at
            && latest_tick_at.is_none_or(|prev| ts >= prev)
        {
            latest_tick_at = Some(ts);
            latest_tick_outcome = sched["lastOutcome"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or_else(|| live.and_then(|a| a.last_outcome.as_deref()));
        }
    }

    if launches == 0 && history.is_empty() && latest_tick_at.is_none() {
        return None;
    }
    let at = latest_tick_at.or(latest_run_at).or_else(|| epoch_ms_u64(doc.get("updatedAt")))?;
    let outcome = if doc["status"].as_str() == Some("running") {
        "launched"
    } else {
        match latest_tick_outcome {
            Some("waiting") => "waiting",
            Some("unread" | "failed" | "error") => "unread",
            Some("skipped" | "idle") => "idle",
            Some("triggered" | "launched") => "launched",
            _ => {
                if doc["status"].as_str() == Some("idle") {
                    "waiting"
                } else {
                    "idle"
                }
            }
        }
    };
    let mut last = json!({
        "outcome": outcome,
        "missionID": mission_id,
        "launches": launches,
        "history": history,
        "at": at,
    });
    if let Some(sid) = doc["sessionID"].as_str().filter(|s| valid_id(s, 240)) {
        last["coordinatorSessionID"] = json!(sid);
    }
    Some(last)
}

fn valid_rule_trigger(trigger: &Value) -> bool {
    match trigger["type"].as_str() {
        Some("cron") => trigger["cron"].as_str().is_some_and(|s| !s.trim().is_empty()),
        Some("every") => trigger["every"].as_str().is_some_and(|s| !s.trim().is_empty()),
        Some("at") => trigger["at"].as_str().is_some_and(|s| !s.trim().is_empty()),
        Some("event") => {
            trigger["server"].as_str().is_some_and(|s| !s.trim().is_empty())
                && trigger["event"].as_str().is_some_and(|s| !s.trim().is_empty())
        }
        _ => false,
    }
}

fn spent_one_shot(schedule: &Value, now: i64) -> bool {
    let trigger = &schedule["trigger"];
    if trigger["type"] != "at" {
        return false;
    }
    if schedule["lastTickAt"].is_number() {
        return true;
    }
    // Relative deadlines belong to the plugin's private registration record.
    let Some(at) = trigger["at"].as_str() else { return false };
    if let Ok(instant) =
        chrono::DateTime::parse_from_rfc3339(at).or_else(|_| chrono::DateTime::parse_from_str(at, "%Y-%m-%dT%H:%M%#z"))
    {
        return instant.timestamp_millis() <= now;
    }
    let Ok(local) = chrono::NaiveDateTime::parse_from_str(at, "%Y-%m-%dT%H:%M")
        .or_else(|_| chrono::NaiveDateTime::parse_from_str(at, "%Y-%m-%dT%H:%M:%S%.f"))
    else {
        return false;
    };
    let zone = trigger["tz"].as_str().unwrap_or("UTC");
    if zone.starts_with(['+', '-']) && super::time_zone::valid(zone) {
        return chrono::DateTime::parse_from_str(&format!("{local}{zone}"), "%Y-%m-%d %H:%M:%S%.f%#z")
            .is_ok_and(|instant| instant.timestamp_millis() <= now);
    }
    super::time_zone::parse(zone)
        .and_then(|tz| {
            local.and_local_timezone(tz).latest().or_else(|| {
                // Match the engine's forward shift, preserving the minute within the skipped interval.
                let gap = chrono_tz::GapInfo::new(&local, &tz)?;
                let (begin, _) = gap.begin?;
                gap.end?.checked_add_signed(local - begin)
            })
        })
        .is_some_and(|instant| instant.timestamp_millis() <= now)
}

#[test]
fn one_shot_in_the_spring_gap_expires_at_the_shifted_local_minute() {
    let schedule = json!({"trigger":{"type":"at","at":"2026-03-29T02:30","tz":"Europe/Paris"}});
    let due = chrono::DateTime::parse_from_rfc3339("2026-03-29T01:30:00Z").unwrap().timestamp_millis();
    assert!(!spent_one_shot(&schedule, due - 1));
    assert!(spent_one_shot(&schedule, due));
}

#[test]
fn one_shot_expiration_respects_the_calendar_time_zone() {
    let now = chrono::DateTime::parse_from_rfc3339("2026-12-24T09:00:00Z").unwrap().timestamp_millis();
    for (tz, spent) in [("Asia/Tokyo", true), ("America/New_York", false), ("+01:00", true), ("-01:00", false)] {
        let schedule = json!({"trigger":{"type":"at","at":"2026-12-24T09:30","tz":tz}});
        assert_eq!(spent_one_shot(&schedule, now), spent, "{tz}");
    }
}

fn failed_registration(schedule: &Value, now: i64) -> bool {
    schedule["enabled"] == true
        && schedule.get("automationID").is_none()
        && schedule["lastOutcome"] == "failed"
        && matches!(schedule["trigger"]["type"].as_str(), Some("cron" | "every" | "at"))
        && !spent_one_shot(schedule, now)
}

fn partial_calendar(doc: &Value, now: i64) -> bool {
    matches!(doc["status"].as_str(), Some("idle" | "running"))
        && doc["schedules"].as_array().is_some_and(|schedules| schedules.iter().any(|s| failed_registration(s, now)))
}

// Mutation receipts cover the requested plan, including rows omitted from display.
pub(super) fn incomplete_registration(doc: &Value, now: i64) -> bool {
    partial_calendar(doc, now)
        || doc["schedules"]
            .as_array()
            .is_some_and(|rules| rules.iter().any(|s| s["enabled"] == true && !valid_rule_trigger(&s["trigger"])))
}

pub(super) fn project_calendar_view(doc: &Value, automations: &HashMap<String, AutomationLive>) -> Option<Value> {
    if matches!(doc["status"].as_str(), Some("completed" | "failed" | "stopped")) {
        return None;
    }
    let schedules = doc["schedules"].as_array()?;
    if schedules.is_empty() {
        return None;
    }
    let mission_id = doc["id"].as_str().filter(|s| valid_id(s, 240))?;
    let view_id = calendar_view_id(doc)?;
    let title = doc["title"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| doc["objective"].as_str().map(str::trim).filter(|s| !s.is_empty()))
        .unwrap_or(mission_id);
    let paused = doc["status"] == "paused";
    let default_dir = doc["projectCanonical"].as_str().map(str::trim).filter(|s| !s.is_empty());
    let launch_when = project_launch_when(schedules, default_dir);

    let now = chrono::Utc::now().timestamp_millis();
    let partial = partial_calendar(doc, now);
    // launch.when can stand in for failed triggers only if the client still receives a nonempty rule list.
    let omit_failed = partial && launch_when.is_some() && schedules.iter().any(|s| !failed_registration(s, now));
    let mut seen_rule_ids: HashSet<String> = HashSet::new();
    let mut rules = Vec::with_capacity(schedules.len());
    for (index, sched) in schedules.iter().enumerate() {
        let trigger = &sched["trigger"];
        let failed = partial && failed_registration(sched, now);
        let pending = sched.get("automationID").is_none()
            && (paused
                || doc["status"] == "draft"
                || sched["enabled"] == false
                || spent_one_shot(sched, now)
                || failed);
        let displayable = valid_rule_trigger(trigger);
        let automation_id = if pending {
            if !displayable || failed && omit_failed {
                continue;
            }
            Some(format!("pending:{index}"))
        } else {
            if !displayable {
                return None;
            }
            sched["automationID"].as_str().filter(|s| valid_id(s, 240)).map(str::to_owned)
        };
        if let Some(id) = &automation_id
            && !seen_rule_ids.insert(id.clone())
        {
            return None;
        }
        let live = sched["automationID"].as_str().and_then(|id| automations.get(id));
        let tz = trigger["tz"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| live.and_then(|a| a.tz.as_deref()))
            .unwrap_or("UTC");
        let mut rule = json!({
            "automationID": automation_id,
            "trigger": trigger,
            "tz": tz,
            "runCount": live.map_or(0, |a| a.run_count),
        });
        if !paused && let Some(next_due) = live.and_then(|a| a.next_due_at) {
            rule["nextDueAt"] = json!(next_due);
        }
        if let Some(last_run) = epoch_ms_u64(sched.get("lastTickAt")).or_else(|| live.and_then(|a| a.last_run_at)) {
            rule["lastRunAt"] = json!(last_run);
        }
        if let Some(outcome) = sched["lastOutcome"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| live.and_then(|a| a.last_outcome.as_deref()))
        {
            rule["lastOutcome"] = json!(outcome);
        }
        rules.push(rule);
    }
    if rules.is_empty() {
        return None;
    }
    let mut mission = json!({
        "title": doc["title"],
        "objective": doc["objective"],
        "notes": doc["notes"],
        "template": normalize_template(doc["template"].as_str()),
        "taskMode": "native",
    });
    if let Some(sid) = doc["sessionID"].as_str().filter(|s| valid_id(s, 240)) {
        mission["coordinatorSessionID"] = json!(sid);
    }
    if let Some(profiles) = doc.get("profiles").filter(|v| v.is_object()) {
        mission["profiles"] = profiles.clone();
    }
    if let Some(parent_id) = doc["parentID"].as_str().filter(|s| valid_id(s, 240)) {
        mission["parentID"] = json!(parent_id);
    }
    let mut view = json!({
        "id": view_id,
        "title": truncate_utf16(title, 240),
        "paused": paused,
        "missionID": mission_id,
        "mission": mission,
        "rules": rules,
    });
    if let Some(when) = launch_when {
        view["launch"] = json!({ "when": when });
    }
    if let Some(last) = project_last_state(doc, mission_id, schedules, automations) {
        view["last"] = last;
    }
    Some(view)
}

#[cfg(test)]
mod calendar_launch_count {
    use super::*;

    fn project(launches: Option<u64>, statuses: &[&str]) -> Value {
        let runs: Vec<_> = statuses.iter().enumerate().map(|(i, status)| {
            json!({"id": format!("run_{i}"), "trigger": "schedule", "status": status, "startedAt": 1000 + i})
        }).collect();
        let mut doc = json!({
            "id": "msn_count", "status": "idle", "title": "Daily", "objective": "Check", "runs": runs,
            "schedules": [{
                "id": "cal:cal_count", "name": "Daily", "kind": "mission", "enabled": true,
                "trigger": {"type": "cron", "cron": "0 9 * * *", "tz": "UTC"},
                "automationID": "aut_daily", "lastTickAt": 2000, "lastOutcome": "skipped"
            }]
        });
        if let Some(total) = launches {
            doc["launches"] = json!(total);
        }
        let live = HashMap::from([("aut_daily".to_owned(), AutomationLive { run_count: 40, ..Default::default() })]);
        project_calendar_view(&doc, &live).unwrap()
    }

    #[test]
    fn projects_admissions_beyond_the_run_window() {
        let view = project(Some(31), &["completed"; 30]);
        assert_eq!(view["rules"][0]["runCount"], 40);
        assert_eq!(view["last"]["history"].as_array().unwrap().len(), 20);
        assert_eq!(view["last"]["launches"], 31);
    }

    #[test]
    fn preserves_the_v2_total_across_the_latest_launch_and_twenty_older_receipts() {
        let view = project(Some(37), &["completed"; 21]);
        assert_eq!(view["last"]["launches"], 37);
    }

    #[test]
    fn falls_back_to_non_skipped_runs_only_when_the_total_is_absent() {
        let view = project(None, &["completed", "skipped", "failed", "stopped"]);
        assert_eq!(view["last"]["launches"], 3);
        assert_eq!(view["last"]["history"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn keeps_an_explicit_zero_after_a_failed_v2_reservation() {
        let view = project(Some(0), &["failed"]);
        assert_eq!(view["last"]["launches"], 0);
        assert_eq!(view["last"]["history"][0]["outcome"], "failed");
    }

    #[test]
    fn a_refused_reservation_remains_visible_without_an_automation_tick() {
        let doc = json!({
            "status": "idle", "launches": 0,
            "runs": [{"status": "failed", "startedAt": 1000, "endedAt": 1010}]
        });
        let last = project_last_state(&doc, "msn_count", &[], &HashMap::new()).unwrap();
        assert_eq!(last["launches"], 0);
        assert_eq!(last["at"], 1010);
        assert_eq!(last["history"], json!([{"at": 1010, "outcome": "failed"}]));
    }
}
