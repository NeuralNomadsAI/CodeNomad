//! `ServiceUsageCache`: eight validated service-wide `tools=none` snapshots and period choices,
//! evicted oldest first. Filtered (`scope=project` or explicit `scope`/`tools`) queries never
//! read from or write to this cache.

use serde_json::{Value, json};

use crate::{App, settings::Kind};

use super::{DAY_F64, PERIODS, ToolMode, timezone, validate};

const LIMIT: usize = 1_048_576;

fn stored(app: &App) -> Value {
    app.settings.owner(Kind::State, "ui").get("serviceUsage").cloned().unwrap_or(Value::Null)
}

fn hex64(v: &Value) -> Option<String> {
    v.as_str().filter(|s| s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))).map(str::to_owned)
}

fn period_of(v: &Value) -> Option<f64> {
    v.as_f64().filter(|d| PERIODS.contains(d))
}

/// The persisted snapshot schema's parse output: unknown keys dropped, `None` when invalid.
pub(super) fn snapshot(v: &Value) -> Option<Value> {
    if v.get("scope")? != "service" || v.get("projectId").is_some_and(|p| !p.is_null()) {
        return None;
    }
    let stats = validate::validate_stats(
        v.get("stats")?,
        None,
        ToolMode::None,
        validate::MAX_CACHE_ACTIVITY_DAYS,
        validate::MAX_CACHE_MODELS,
        0,
    )
    .ok()?;
    Some(json!({ "scope": "service", "stats": stats }))
}

pub(super) fn entry(v: &Value) -> Option<Value> {
    let identity = hex64(v.get("identity")?)?;
    let days = period_of(v.get("days")?)?;
    let zone = timezone(v.get("timezone")?.as_str())?;
    let snapshot = snapshot(v.get("snapshot")?)?;
    let range = &snapshot["stats"]["range"];
    (range["to"].as_f64()? - range["from"].as_f64()? == days * DAY_F64)
        .then(|| json!({ "identity": identity, "days": days as u64, "timezone": zone, "snapshot": snapshot }))
}

fn selection(v: &Value) -> Option<Value> {
    let (owner, zone, days) =
        (hex64(v.get("owner")?)?, timezone(v.get("timezone")?.as_str())?, period_of(v.get("days")?)?);
    Some(json!({ "owner": owner, "timezone": zone, "days": days as u64 }))
}

fn entries(app: &App) -> Vec<Value> {
    let value = stored(app);
    let Some(list) = value.get("entries").and_then(Value::as_array).filter(|_| value["version"] == 1) else {
        return Vec::new();
    };
    if list.len() > 8 || Value::Array(list.clone()).to_string().len() > LIMIT {
        return Vec::new();
    }
    list.iter().filter_map(entry).collect()
}

fn selections(app: &App) -> Vec<Value> {
    let value = stored(app);
    value
        .get("selections")
        .and_then(Value::as_array)
        .filter(|s| s.len() <= 8)
        .and_then(|s| s.iter().map(selection).collect::<Option<Vec<_>>>())
        .unwrap_or_default()
}

pub(super) fn period(app: &App, owner: &str, zone: &str) -> f64 {
    selections(app)
        .iter()
        .find(|s| s["owner"] == owner && s["timezone"] == zone)
        .and_then(|s| s["days"].as_f64())
        .unwrap_or(30.0)
}

fn save(app: &App, mut entries: Vec<Value>, selections: Vec<Value>) {
    while !entries.is_empty() && json!({ "entries": entries, "selections": selections }).to_string().len() > LIMIT {
        entries.pop();
    }
    let patch = json!({ "serviceUsage": { "version": 1, "entries": entries, "selections": selections } });
    // Optional display state: a failed write never fails the Stats read.
    let _ = crate::settings::patch_owner(app, Kind::State, "ui", patch);
}

pub(super) fn select(app: &App, owner: &str, zone: &str, days: f64) {
    let Some(chosen) = selection(&json!({ "owner": owner, "timezone": zone, "days": days })) else { return };
    let previous = selections(app);
    if previous
        .first()
        .is_some_and(|p| p["owner"] == owner && p["timezone"] == zone && p["days"].as_f64() == Some(days))
    {
        return;
    }
    let mut list = vec![chosen];
    list.extend(previous.into_iter().filter(|p| p["owner"] != owner || p["timezone"] != zone));
    list.truncate(8);
    save(app, entries(app), list);
}

pub(super) fn get(app: &App, identity: &str, zone: &str, days: Option<f64>, owner: &str) -> (u64, Option<Value>) {
    let count = days.unwrap_or_else(|| period(app, owner, zone));
    let saved = entries(app)
        .into_iter()
        .find(|e| e["identity"] == identity && e["timezone"] == zone && e["days"].as_f64() == Some(count));
    (count as u64, saved.map(|e| e["snapshot"].clone()))
}

pub(super) fn set(app: &App, identity: &str, zone: &str, days: f64, snapshot: &Value) {
    let Some(parsed) = entry(&json!({ "identity": identity, "timezone": zone, "days": days, "snapshot": snapshot }))
    else {
        return;
    };
    let mut list = vec![parsed];
    list.extend(
        entries(app)
            .into_iter()
            .filter(|e| !(e["identity"] == identity && e["timezone"] == zone && e["days"].as_f64() == Some(days))),
    );
    list.truncate(8);
    save(app, list, selections(app));
}
