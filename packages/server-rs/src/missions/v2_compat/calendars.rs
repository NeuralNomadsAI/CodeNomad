//! Mission calendar HTTP routes: windowed reads enriched with live automations, save/delete, and pause/resume.
//! Active consumers: `crates/codenomad-client/src/missions/calendars.rs` (+ `pages.rs`),
//! `packages/rune-app/src/missions/{calendars,lifecycle}/`, and `packages/server-rs/src/previews/backend/relay.rs`.
use super::super::engine;
use super::super::inventory;
use super::super::v2_compat_calendars::{
    calendar_view_id, fetch_live_automations, incomplete_registration, project_calendar_view,
};
use super::super::v3_rpc::{OpenedWorkspace, acquire_slot, call_opened_rpc, call_rpc, valid_id};
use super::actions::dispatch_control;
use super::calendar_schedules::{CalendarSchedulesUpdate, extract_calendar_schedules};
use super::projection::normalize_template;
use super::{
    JS_MAX, conflict, document_revision, ensure_affected, ensure_owned, expected_revision, receipts, truncate_utf16,
};
use crate::{Error, Shared};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode as Status,
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

pub(super) fn calendar_unsupported_event() -> Error {
    (
        Status::UNPROCESSABLE_ENTITY,
        Json(json!({
            "error": "Mission calendar requires a cron schedule",
            "code": "calendar-unsupported",
            "reason": "event",
        })),
    )
}

pub(super) fn is_active_calendar_doc(doc: &Value) -> bool {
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
    let now = jiff::Timestamp::now().as_millisecond();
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
    let automations = match engine::record(app)? {
        Some(record) => {
            let missions = page.missions.iter().filter_map(|doc| doc["id"].as_str().map(str::to_owned)).collect();
            engine::calendar::automations(record, missions).await.map_err(|_| calendar_unavailable())?
        }
        None => fetch_live_automations(app, &opened, &automation_ids).await,
    };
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

pub(super) async fn calendars_list(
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

fn calendar_missing() -> Error {
    (Status::NOT_FOUND, Json(json!({ "error": "Calendar not found", "code": "calendar-missing" })))
}

pub(super) fn calendar_invalid_input(message: &str) -> Error {
    (Status::BAD_REQUEST, Json(json!({ "error": message, "code": "calendar-input-invalid" })))
}

pub(super) fn build_calendar_create_input(raw: &Value, calendar_id: Option<&str>) -> Result<Value, Error> {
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

pub(super) async fn calendars_create(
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

pub(super) fn build_calendar_save_input(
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
pub(super) enum CalendarSavePlan {
    Noop,
    Update(Value),
    Create(Value),
}

fn is_calendar_create_request(raw: &Value) -> bool {
    raw.get("configuration").is_some_and(Value::is_object) && raw.get("paused").and_then(Value::as_bool).is_some()
}

pub(super) fn plan_calendar_save(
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

pub(super) async fn calendars_save(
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
            let _slot = acquire_slot(&app.mission_control_slot).await?;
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

pub(super) async fn calendars_delete(
    State(app): State<Shared>,
    Path((wid, calendar_id)): Path<(String, String)>,
) -> Result<Json<Value>, Error> {
    if !valid_id(&calendar_id, 240) {
        return Err(calendar_invalid_input("Invalid calendar ID"));
    }
    let slot = acquire_slot(&app.mission_control_slot).await?;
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

pub(super) async fn calendars_action(
    State(app): State<Shared>,
    Path((wid, calendar_id, action)): Path<(String, String, String)>,
    body: axum::body::Bytes,
) -> Result<Json<Value>, Error> {
    if !valid_id(&calendar_id, 240) || !matches!(action.as_str(), "pause" | "resume") {
        return Err(calendar_invalid_input("Invalid calendar action"));
    }
    let condition = calendar_condition(&body)?;
    let _slot = acquire_slot(&app.mission_control_slot).await?;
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
