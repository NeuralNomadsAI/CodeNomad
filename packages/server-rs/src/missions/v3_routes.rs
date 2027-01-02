//! Missions v3 HTTP routes: validated requests to the engine.
use super::{
    v2_compat::truncate_utf16,
    v2_compat_calendars::launch_count,
    v3_reads,
    v3_rpc::{call_rpc, valid_id},
};
use crate::{Error, Shared, error};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode as Status,
    response::{IntoResponse, Response},
    routing::{get, patch, post},
};
use serde::Deserialize;
use serde_json::{Value, json};

/// The summaries of the playbooks the Playbook view reads.
static V3_PLAYBOOKS_JSON: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    let playbooks: Vec<Value> = super::v2_compat::PLAYBOOKS["playbooks"]
        .as_array()
        .map(|list| {
            list.iter()
                .map(|p| {
                    let roles: Vec<Value> = p["roles"].as_array().into_iter().flatten().map(|r| r["id"].clone()).collect();
                    json!({ "id": p["id"], "name": p["title"], "summary": p["summary"], "roles": roles, "guidance": p["sequence"] })
                })
                .collect()
        })
        .unwrap_or_default();
    json!({ "playbooks": playbooks }).to_string()
});

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/missions/v3/playbooks", get(playbooks))
        .route("/api/workspaces/{id}/missions/v3", get(list).post(create))
        .route("/api/workspaces/{id}/missions/v3/summaries", get(summaries))
        .route("/api/workspaces/{id}/missions/v3/{mission}", get(get_one).patch(update).delete(delete_one))
        .route("/api/workspaces/{id}/missions/v3/{mission}/steps/{step}", patch(update_step))
        .route("/api/workspaces/{id}/missions/v3/{mission}/map", get(v3_reads::map))
        .route("/api/workspaces/{id}/missions/v3/{mission}/text", get(v3_reads::text))
        .route("/api/workspaces/{id}/missions/v3/{mission}/control", post(control))
}

async fn playbooks() -> Response {
    ([(axum::http::header::CONTENT_TYPE, "application/json")], V3_PLAYBOOKS_JSON.as_str()).into_response()
}

async fn list(State(app): State<Shared>, Path(wid): Path<String>) -> Result<Json<Value>, Error> {
    let (opened, output) = call_rpc(&app, &wid, "list", json!({}), false).await?;
    let items = output["missions"].as_array().ok_or_else(|| error(Status::BAD_GATEWAY, "Malformed Mission list"))?;
    if !items.iter().all(|item| opened.owns_doc(&item["mission"])) {
        return Err(error(Status::BAD_GATEWAY, "Mission ownership mismatch"));
    }
    Ok(Json(output))
}

/// Every Mission of the project in one answer, the newest first, without its steps and long texts.
async fn summaries(State(app): State<Shared>, Path(wid): Path<String>) -> Result<Json<Value>, Error> {
    let (opened, output) = call_rpc(&app, &wid, "summaries", json!({}), false).await?;
    let missions = output["missions"].as_array().ok_or_else(|| error(Status::BAD_GATEWAY, "Malformed Mission list"))?;
    if !missions.iter().all(|mission| opened.owns_doc(mission)) {
        return Err(error(Status::BAD_GATEWAY, "Mission ownership mismatch"));
    }
    let missions: Vec<_> = missions.iter().map(summary).collect();
    Ok(Json(json!({ "projectID": opened.project, "missions": missions })))
}

pub(super) fn summary(mission: &Value) -> Value {
    let runs = mission["runs"].as_array().map(Vec::as_slice).unwrap_or_default();
    let ended = runs.iter().rev().map(|run| &run["status"]).find(|status| *status != "running" && *status != "skipped");
    let mut row = json!({
        "id": mission["id"],
        "parentID": mission["parentID"],
        "title": mission["title"],
        "excerpt": truncate_utf16(mission["objective"].as_str().unwrap_or_default(), 1004),
        "status": mission["status"],
        "scheduled": mission["scheduled"] == true,
        // Whether a pass is open, paused or not, and how the latest ended one went.
        "open": mission["stopPending"] == true || runs.iter().any(|run| run["status"] == "running"),
        "lastOutcome": ended,
        "passes": launch_count(mission),
        "steps": mission["taskCount"],
        "sessionID": mission["sessionID"],
        "revision": mission["revision"],
        "updatedAt": mission["updatedAt"],
    });
    if mission["unattended"] == true {
        row["unattended"] = json!(true);
    }
    if mission["waitingInput"] == true {
        row["waitingInput"] = json!(true);
    }
    row
}

async fn get_one(
    State(app): State<Shared>,
    Path((wid, mission_id)): Path<(String, String)>,
) -> Result<Json<Value>, Error> {
    if !valid_id(&mission_id, 240) {
        return Err(error(Status::BAD_REQUEST, "Invalid Mission ID"));
    }
    let (opened, output) = call_rpc(&app, &wid, "get", json!({ "missionID": mission_id }), false).await?;
    let tree_ok = output["tree"].as_array().is_some_and(|docs| docs.iter().all(|doc| opened.owns_doc(doc)));
    if !opened.owns_doc(&output["mission"]) || !tree_ok {
        return Err(error(Status::BAD_GATEWAY, "Mission ownership mismatch"));
    }
    Ok(Json(output))
}

async fn create(
    State(app): State<Shared>,
    Path(wid): Path<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, Error> {
    if !body.is_object() {
        return Err(error(Status::BAD_REQUEST, "Invalid Mission creation payload"));
    }
    let (opened, output) = call_rpc(&app, &wid, "create", body, true).await?;
    if !opened.owns_doc(&output) {
        return Err(error(Status::BAD_GATEWAY, "Mission ownership mismatch"));
    }
    Ok(Json(output))
}

async fn update(
    State(app): State<Shared>,
    Path((wid, mission_id)): Path<(String, String)>,
    Json(mut body): Json<Value>,
) -> Result<Json<Value>, Error> {
    if !valid_id(&mission_id, 240) {
        return Err(error(Status::BAD_REQUEST, "Invalid Mission ID"));
    }
    let Some(obj) = body.as_object_mut() else {
        return Err(error(Status::BAD_REQUEST, "Invalid Mission update payload"));
    };
    if obj.is_empty() {
        return Err(error(Status::BAD_REQUEST, "Empty Mission update payload"));
    }
    obj.remove("preserveUnchangedProfiles");
    obj.insert("missionID".into(), json!(mission_id));
    let (opened, output) = call_rpc(&app, &wid, "update", body, true).await?;
    if !opened.owns_doc(&output) {
        return Err(error(Status::BAD_GATEWAY, "Mission ownership mismatch"));
    }
    Ok(Json(output))
}

async fn control(
    State(app): State<Shared>,
    Path((wid, mission_id)): Path<(String, String)>,
    Json(mut body): Json<Value>,
) -> Result<Json<Value>, Error> {
    if !valid_id(&mission_id, 240) {
        return Err(error(Status::BAD_REQUEST, "Invalid Mission ID"));
    }
    let Some(obj) = body.as_object_mut() else {
        return Err(error(Status::BAD_REQUEST, "Invalid Mission control payload"));
    };
    obj.insert("missionID".into(), json!(mission_id));
    let (opened, output) = call_rpc(&app, &wid, "control", body, true).await?;
    if let Some(mission) = output.get("mission").filter(|v| v.is_object())
        && !opened.owns_doc(mission)
    {
        return Err(error(Status::BAD_GATEWAY, "Mission ownership mismatch"));
    }
    Ok(Json(output))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeleteQuery {
    delete_sessions: Option<bool>,
}

async fn update_step(
    State(app): State<Shared>,
    Path((wid, mission_id, step_key)): Path<(String, String, String)>,
    Json(mut body): Json<Value>,
) -> Result<Json<Value>, Error> {
    if !valid_id(&mission_id, 240) || !valid_id(&step_key, 240) {
        return Err(error(Status::BAD_REQUEST, "Invalid Mission or step ID"));
    }
    let Some(obj) = body.as_object_mut() else {
        return Err(error(Status::BAD_REQUEST, "Invalid step update payload"));
    };
    if !["title", "brief", "role"].iter().any(|field| obj.contains_key(*field)) {
        return Err(error(Status::BAD_REQUEST, "Empty step update payload"));
    }
    obj.insert("missionID".into(), json!(mission_id));
    obj.insert("stepKey".into(), json!(step_key));
    let (opened, output) = call_rpc(&app, &wid, "update_step", body, true).await?;
    if !opened.owns_doc(&output) {
        return Err(error(Status::BAD_GATEWAY, "Mission ownership mismatch"));
    }
    Ok(Json(output))
}

async fn delete_one(
    State(app): State<Shared>,
    Path((wid, mission_id)): Path<(String, String)>,
    Query(query): Query<DeleteQuery>,
) -> Result<Json<Value>, Error> {
    if !valid_id(&mission_id, 240) {
        return Err(error(Status::BAD_REQUEST, "Invalid Mission ID"));
    }
    let mut input = json!({ "missionID": mission_id });
    if let Some(delete_sessions) = query.delete_sessions {
        input["deleteSessions"] = json!(delete_sessions);
    }
    let (_opened, output) = call_rpc(&app, &wid, "delete", input, true).await?;
    Ok(Json(output))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_summary_tells_the_open_pass_from_the_latest_ended_one() {
        let mission = json!({
            "id": "msn_1", "parentID": null, "title": "T", "objective": "O".repeat(2000), "status": "paused",
            "scheduled": true, "launches": 40, "taskCount": 3, "sessionID": "ses_1", "revision": 7, "updatedAt": 9,
            "runs": [{ "status": "failed" }, { "status": "skipped" }, { "status": "running" }],
        });
        let mut expected = json!({
            "id": "msn_1", "parentID": null, "title": "T", "excerpt": "O".repeat(1004), "status": "paused",
            "scheduled": true, "open": true, "lastOutcome": "failed", "passes": 40, "steps": 3, "sessionID": "ses_1",
            "revision": 7, "updatedAt": 9,
        });
        assert_eq!(summary(&mission), expected);
        let mut draft = mission;
        draft["runs"] = json!([{ "status": "skipped" }]);
        draft["launches"] = Value::Null;
        expected["passes"] = json!(0);
        expected["open"] = json!(false);
        expected["lastOutcome"] = Value::Null;
        assert_eq!(summary(&draft), expected);
    }

    #[test]
    fn playbook_summaries_come_from_the_playbooks_of_the_engine() {
        let summaries: Value = serde_json::from_str(&V3_PLAYBOOKS_JSON).unwrap();
        let ids: Vec<&str> =
            summaries["playbooks"].as_array().unwrap().iter().filter_map(|p| p["id"].as_str()).collect();
        assert_eq!(ids, ["custom", "debug", "wayfinder", "delivery", "compare"]);
        assert_eq!(summaries["playbooks"][4]["roles"], json!(["model-a", "model-b", "comparator"]));
    }

    #[test]
    fn summary_exposes_unattended_and_waiting_input_only_when_true() {
        let base = json!({
            "id": "msn_2", "parentID": null, "title": "Nightly", "objective": "Watch", "status": "paused",
            "scheduled": true, "launches": 1, "taskCount": 2, "sessionID": "ses_2", "revision": 3, "updatedAt": 10,
            "runs": [{ "status": "running" }],
        });
        let plain = summary(&base);
        assert!(plain.get("unattended").is_none());
        assert!(plain.get("waitingInput").is_none());

        let mut waiting = base;
        waiting["unattended"] = json!(true);
        waiting["waitingInput"] = json!(true);
        let projected = summary(&waiting);
        assert_eq!(projected["unattended"], json!(true));
        assert_eq!(projected["waitingInput"], json!(true));
    }
}
