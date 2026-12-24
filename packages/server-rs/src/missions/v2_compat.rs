//! HTTP compatibility adapter over `missions-v3` RPCs, split by route family.
//!
//! A remote or mobile application can be older than its server. A family retires in the stable release after the first
//! one whose application no longer calls it, never in the same one.
//!
//! Active families and retirement conditions:
//! - Playbooks (`GET /api/missions/playbooks`): full contract with rendered instructions for Rune's Playbook view
//!   (`codenomad-client/src/missions/playbooks.rs`); retire once Rune reads full playbooks from `/missions/v3`.
//! - Panel pages (`POST /api/workspaces/{id}/missions/panel-page`): 64 KiB cursor-chunked envelopes (`summaries`,
//!   `mission`, `tasks`, `task-marks`, `activity`) for Rune's Mission directory and detail panel
//!   (`codenomad-client/src/missions/{directory,detail,task_marks,activity}.rs`); retire once Rune migrates off v2
//!   panel-page envelopes.
//! - Content slices (`GET /api/workspaces/{id}/missions/{mission}/content`): UTF-16 offset/digest body slices for
//!   Rune's reader (`codenomad-client/src/missions/content.rs`); retire once Rune reads bodies from v3.
//! - One-time CRUD, control & recovery (`POST /missions`, `GET /missions/creation/{request}`,
//!   `PATCH|DELETE /missions/{mission}`, `POST /missions/{mission}/{control,recover}`): idempotent creation/control
//!   receipts, optimistic revision checks, and launch-criteria updates
//!   (`codenomad-client/src/missions/{one_time,lifecycle,recovery}.rs`); retire once Rune uses `/missions/v3`
//!   directly with native idempotency.
//! - Calendars (`GET|POST /missions/calendars`, `PUT|DELETE /missions/calendars/{calendar}`,
//!   `POST /missions/calendars/{calendar}/{pause,resume}`): windowed calendar reads enriched with live automations
//!   and bidirectional `launch.when` schedule mapping (`codenomad-client/src/missions/calendars.rs`,
//!   `previews/backend/relay.rs`); retire once Rune adopts native v3 schedule management.
mod actions;
mod calendar_schedules;
mod calendars;
mod panel;
mod projection;
#[path = "v2_compat_receipts.rs"]
pub(super) mod receipts;

use super::v3_rpc::{OpenedWorkspace, call_rpc, valid_id};
use crate::{App, Error, Shared, error};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, RawQuery},
    http::StatusCode as Status,
    response::{IntoResponse, Response},
    routing::{get, patch, post, put},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub(super) use calendar_schedules::rebuild_schedules_from_launch_when;
pub(super) use projection::{map_node_status, normalize_template, task_key};

/// Generated from the engine's playbooks.json by `packages/opencode-plugins/scripts/export-mission-playbooks.ts`.
pub(super) const NATIVE_PLAYBOOKS: &str = include_str!("../../contracts/mission-playbooks-native.json");
const PANEL_PAGE_LIMIT: usize = 50;
/// Piece text per panel-page response; with envelope and piece metadata this stays under 64 KiB.
const PAGE_SLICE_BYTES: usize = 48 * 1024;
const ACTOR_PAGE_LIMIT: usize = 160;
const MISSION_MAX_NODES: usize = 128; // missions-v3/schema.ts
pub(super) const JS_MAX: u64 = (1 << 53) - 1;

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/missions/playbooks", get(playbooks))
        .route("/api/workspaces/{id}/missions", post(actions::create))
        .route(
            "/api/workspaces/{id}/missions/calendars",
            get(calendars::calendars_list).post(calendars::calendars_create),
        )
        .route(
            "/api/workspaces/{id}/missions/calendars/{calendar}",
            put(calendars::calendars_save).delete(calendars::calendars_delete),
        )
        .route("/api/workspaces/{id}/missions/calendars/{calendar}/{action}", post(calendars::calendars_action))
        .route("/api/workspaces/{id}/missions/creation/{request}", get(actions::creation_receipt))
        .route("/api/workspaces/{id}/missions/{mission}/control", post(actions::control))
        .route("/api/workspaces/{id}/missions/{mission}/recover", post(actions::recover))
        .route("/api/workspaces/{id}/missions/{mission}", patch(actions::update).delete(actions::delete_mission))
        .route("/api/workspaces/{id}/missions/{mission}/content", get(actions::content))
        .route(
            "/api/workspaces/{id}/missions/panel-page",
            post(panel::panel_page).layer(DefaultBodyLimit::max(16 * 1024)),
        )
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

fn ensure_owned(opened: &OpenedWorkspace, doc: &Value) -> Result<(), Error> {
    if !opened.owns_doc(doc) {
        return Err(error(Status::NOT_FOUND, "Mission not found"));
    }
    Ok(())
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

fn document_revision(doc: &Value) -> Result<u64, Error> {
    doc["revision"]
        .as_u64()
        .filter(|r| (1..=JS_MAX).contains(r))
        .ok_or_else(|| error(Status::BAD_GATEWAY, "Invalid Mission revision"))
}

async fn read_target(app: &App, wid: &str, mission_id: &str) -> Result<(OpenedWorkspace, Value), Error> {
    read_document(app, wid, mission_id, json!({"compact":true})).await
}

pub(super) async fn read_document(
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

#[cfg(test)]
use super::v2_compat_calendars::{calendar_view_id, project_calendar_view};
#[cfg(test)]
use super::v2_compat_content::build_content_response;
#[cfg(test)]
use actions::{build_control_response, build_create_response};
#[cfg(test)]
use axum::extract::Path;
#[cfg(test)]
use calendars::{
    CalendarSavePlan, build_calendar_create_input, build_calendar_save_input, is_active_calendar_doc,
    plan_calendar_save,
};
#[cfg(test)]
use panel::{build_activity_envelope, build_mission_header_envelope, build_tasks_envelope, list_window, paginate};
#[cfg(test)]
use projection::{
    actor_count, body_descriptor, project_map_header, project_summary, project_task_window, project_tasks_and_reports,
};
#[cfg(test)]
use std::collections::HashMap;

#[cfg(test)]
#[path = "v2_compat_tests.rs"]
mod tests;