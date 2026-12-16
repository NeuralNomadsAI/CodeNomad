//! Native Missions v3 HTTP routes: thin validated proxy over `codenomad.missions` RPCs.
use super::v3_rpc::{call_rpc, valid_id};
use crate::{Error, Shared, error};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode as Status,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};

/// The engine's playbook summaries (`codenomad.missions` `playbooks` RPC shape), derived from the same contract
/// the Playbook view reads.
static V3_PLAYBOOKS_JSON: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    let contract: Value = serde_json::from_str(super::v2_compat::NATIVE_PLAYBOOKS).unwrap_or_default();
    let playbooks: Vec<Value> = contract["playbooks"]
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
        .route("/api/workspaces/{id}/missions/v3/{mission}", get(get_one).patch(update).delete(delete_one))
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
    fn playbook_summaries_come_from_the_generated_contract() {
        let summaries: Value = serde_json::from_str(&V3_PLAYBOOKS_JSON).unwrap();
        let ids: Vec<&str> =
            summaries["playbooks"].as_array().unwrap().iter().filter_map(|p| p["id"].as_str()).collect();
        assert_eq!(ids, ["custom", "debug", "wayfinder", "delivery", "compare"]);
        assert_eq!(summaries["playbooks"][4]["roles"], json!(["model-a", "model-b", "comparator"]));
    }
}
