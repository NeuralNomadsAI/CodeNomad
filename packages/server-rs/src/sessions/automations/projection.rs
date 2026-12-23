//! Automation contract validation and projection from OpenCode wire payloads.

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

const MAX_NAME_CHARS: usize = 1024;
const MAX_TEXT_CHARS: usize = 64 * 1024;
const MAX_TZ_CHARS: usize = 128;
const MAX_TRIGGER_CHARS: usize = 256;

pub(super) fn valid_session_id(id: &str) -> bool {
    (4..=512).contains(&id.len())
        && id.starts_with("ses")
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub(super) fn valid_automation_id(id: &str) -> bool {
    id.strip_prefix("aut_").is_some_and(|rest| {
        (1..=256).contains(&rest.len()) && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    })
}

fn trim_chars(text: &str, limit: usize) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() { format!("{head}…") } else { head }
}

fn epoch_millis(value: Option<&Value>) -> Option<f64> {
    let value = value?;
    if let Some(n) = value.as_f64() {
        return n.is_finite().then_some(n);
    }
    let s = value.as_str().filter(|s| !s.is_empty())?;
    if let Ok(dt) = s.parse::<jiff::Timestamp>() {
        return Some(dt.as_millisecond() as f64);
    }
    None
}

pub(super) struct Projected {
    pub(super) automation: Value,
    pub(super) session_id: Option<String>,
    pub(super) project_id: String,
    pub(super) directory: String,
}

/// Whether the client may edit `raw`: a prompt on a timer (commands, code and event triggers stay with the
/// agent), shown whole, so that saving never writes back a shortened text or hides an expiry.
fn editable(raw: &Value) -> bool {
    let whole = |value: &Value, limit: usize| value.as_str().is_some_and(|s| s.chars().count() <= limit);
    let trigger = &raw["trigger"];
    let timer = trigger["type"].as_str().filter(|kind| matches!(*kind, "at" | "every" | "cron"));
    let expiry_shown = raw["expires"].is_null()
        || epoch_millis(raw.get("expires"))
            .is_some_and(|millis| raw["tz"].as_str().is_some_and(|tz| local_time(millis, tz).is_some()));
    raw["action"]["type"] == "prompt"
        && timer.is_some_and(|kind| whole(&trigger[kind], MAX_TRIGGER_CHARS))
        && whole(&raw["name"], MAX_NAME_CHARS)
        && whole(&raw["action"]["prompt"], MAX_TEXT_CHARS)
        && expiry_shown
}

/// The expiry as a wall-clock time in the automation's zone, the form OpenCode accepts back, with its offset in
/// the hour the clocks repeat; the instant in UTC when the zone is unknown.
fn local_time(millis: f64, tz: &str) -> Option<String> {
    let instant = jiff::Timestamp::from_millisecond(millis as i64).ok()?;
    Some(match instant.in_tz(tz) {
        Ok(zoned) => {
            let repeated = zoned.time_zone().to_ambiguous_timestamp(zoned.datetime()).is_ambiguous();
            zoned.strftime(if repeated { "%Y-%m-%dT%H:%M%:z" } else { "%Y-%m-%dT%H:%M" }).to_string()
        }
        Err(_) => instant.to_string(),
    })
}

/// Identifies the stored definition: an edit is saved only over the one it started from.
fn revision(raw: &Value) -> String {
    let stored = json!([raw["name"], raw["trigger"], raw["action"], raw["tz"], raw["expires"]]);
    format!("{:x}", Sha256::digest(stored.to_string().as_bytes()))
}

pub(super) fn project_automation(raw: &Value) -> Option<Projected> {
    let id = raw["id"].as_str().filter(|id| valid_automation_id(id))?;
    let name = raw["name"].as_str()?;
    let project_id = raw["projectID"].as_str().filter(|s| !s.is_empty())?;
    let directory = raw["directory"].as_str().filter(|s| !s.is_empty())?;
    let session_id = match raw.get("sessionID") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        _ => return None,
    };
    let status = raw["status"].as_str().filter(|s| matches!(*s, "active" | "paused" | "done"))?;
    let tz = raw["tz"].as_str()?;
    let run_count = raw["runCount"].as_u64()?;
    let created_at = epoch_millis(raw.get("time").and_then(|t| t.get("created")))?;
    let updated_at = epoch_millis(raw.get("time").and_then(|t| t.get("updated")))?;

    let trig = &raw["trigger"];
    let trigger = match trig["type"].as_str()? {
        "at" => {
            let at = trig["at"].as_str()?;
            let mut obj = Map::new();
            obj.insert("type".into(), json!("at"));
            obj.insert("at".into(), json!(trim_chars(at, MAX_TRIGGER_CHARS)));
            if let Some(t) = trig["tz"].as_str().filter(|s| !s.is_empty()) {
                obj.insert("tz".into(), json!(trim_chars(t, MAX_TZ_CHARS)));
            }
            Value::Object(obj)
        }
        "every" => {
            let every = trig["every"].as_str()?;
            let mut obj = Map::new();
            obj.insert("type".into(), json!("every"));
            obj.insert("every".into(), json!(trim_chars(every, MAX_TRIGGER_CHARS)));
            if let Some(t) = trig["tz"].as_str().filter(|s| !s.is_empty()) {
                obj.insert("tz".into(), json!(trim_chars(t, MAX_TZ_CHARS)));
            }
            Value::Object(obj)
        }
        "cron" => {
            let cron = trig["cron"].as_str()?;
            let mut obj = Map::new();
            obj.insert("type".into(), json!("cron"));
            obj.insert("cron".into(), json!(trim_chars(cron, MAX_TRIGGER_CHARS)));
            if let Some(t) = trig["tz"].as_str().filter(|s| !s.is_empty()) {
                obj.insert("tz".into(), json!(trim_chars(t, MAX_TZ_CHARS)));
            }
            Value::Object(obj)
        }
        "event" => {
            let server = trig["server"].as_str()?;
            let event = trig["event"].as_str()?;
            json!({
                "type": "event",
                "server": trim_chars(server, 256),
                "event": trim_chars(event, 256),
            })
        }
        _ => return None,
    };

    let act = &raw["action"];
    let action = match act["type"].as_str()? {
        "prompt" => {
            let prompt = act["prompt"].as_str()?;
            let mut obj = Map::new();
            obj.insert("type".into(), json!("prompt"));
            obj.insert("prompt".into(), json!(trim_chars(prompt, MAX_TEXT_CHARS)));
            if let Some(to) = act.get("to").and_then(Value::as_object) {
                let mut target = Map::new();
                if let Some(ses) = to.get("session").and_then(Value::as_str) {
                    target.insert("session".into(), json!(trim_chars(ses, 512)));
                }
                if let Some(sub) = to.get("subagent").and_then(Value::as_str) {
                    target.insert("subagent".into(), json!(trim_chars(sub, 256)));
                }
                if let Some(model) = to.get("model").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                    target.insert("model".into(), json!(trim_chars(model, 256)));
                }
                if !target.is_empty() {
                    obj.insert("target".into(), Value::Object(target));
                }
            }
            Value::Object(obj)
        }
        "code" => {
            let code = act["code"].as_str()?;
            json!({ "type": "code", "code": trim_chars(code, MAX_TEXT_CHARS) })
        }
        "shell" => {
            let command = act["command"].as_str()?;
            json!({ "type": "shell", "command": trim_chars(command, MAX_TEXT_CHARS) })
        }
        _ => return None,
    };

    let mut out = Map::new();
    out.insert("id".into(), json!(id));
    out.insert("name".into(), json!(trim_chars(name, MAX_NAME_CHARS)));
    out.insert("status".into(), json!(status));
    out.insert("trigger".into(), trigger);
    out.insert("tz".into(), json!(trim_chars(tz, MAX_TZ_CHARS)));
    out.insert("action".into(), action);
    out.insert("runCount".into(), json!(run_count));
    if let Some(v) = epoch_millis(raw.get("nextDueAt")) {
        out.insert("nextDueAt".into(), json!(v));
    }
    if let Some(v) = epoch_millis(raw.get("lastRunAt")) {
        out.insert("lastRunAt".into(), json!(v));
    }
    if let Some(outcome) = raw["lastOutcome"]
        .as_str()
        .filter(|s| matches!(*s, "fired" | "late" | "skipped" | "disabled" | "failed" | "expired"))
    {
        out.insert("lastOutcome".into(), json!(outcome));
    }
    if let Some(last_output) = raw["lastOutput"].as_str() {
        out.insert("lastOutput".into(), json!(trim_chars(last_output, MAX_TEXT_CHARS)));
    }
    if let Some(v) = epoch_millis(raw.get("expires")) {
        out.insert("expires".into(), json!(v));
        if let Some(local) = local_time(v, tz) {
            out.insert("expiresLocal".into(), json!(local));
        }
    }
    if editable(raw) {
        out.insert("revision".into(), json!(revision(raw)));
    }
    if let Some(timeout) = raw["timeout"].as_str().filter(|s| !s.is_empty()) {
        out.insert("timeout".into(), json!(trim_chars(timeout, 128)));
    }
    if raw["running"].as_bool() == Some(true) {
        out.insert("running".into(), json!(true));
    }
    if let Some(state) = raw.get("state").filter(|v| !v.is_null())
        && let Ok(encoded) = serde_json::to_string_pretty(state)
    {
        out.insert("stateJson".into(), json!(trim_chars(&encoded, MAX_TEXT_CHARS)));
    }
    out.insert("createdAt".into(), json!(created_at));
    out.insert("updatedAt".into(), json!(updated_at));

    Some(Projected {
        automation: Value::Object(out),
        session_id,
        project_id: project_id.to_owned(),
        directory: directory.to_owned(),
    })
}
