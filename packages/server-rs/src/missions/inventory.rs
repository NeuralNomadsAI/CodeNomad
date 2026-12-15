use super::v3_rpc::{OpenedWorkspace, call_rpc};
use crate::{App, Error, error};
use axum::http::StatusCode as Status;
use serde_json::{Value, json};

#[derive(serde::Deserialize)]
pub(super) struct Inventory {
    pub order: String,
    pub total: usize,
    pub missions: Vec<Value>,
}

pub(super) async fn page(
    app: &App,
    wid: &str,
    view: &str,
    offset: usize,
) -> Result<(OpenedWorkspace, Inventory), Error> {
    read(app, wid, view, offset, None).await
}

pub(super) async fn read(
    app: &App,
    wid: &str,
    view: &str,
    offset: usize,
    mission: Option<&str>,
) -> Result<(OpenedWorkspace, Inventory), Error> {
    let mut input = json!({ "view": view, "offset": offset });
    if let Some(id) = mission {
        input["missionID"] = json!(id);
    }
    let (opened, output) = call_rpc(app, wid, "inventory", input, false).await?;
    let page: Inventory =
        serde_json::from_value(output).map_err(|_| error(Status::BAD_GATEWAY, "Malformed Mission inventory"))?;
    let remaining = page.total.saturating_sub(offset);
    if page.order.len() != 43
        || page.missions.len() > 50
        || mission.is_some_and(|id| page.total > 1 || page.missions.iter().any(|doc| doc["id"] != id))
        || page.missions.len() > remaining
        || (remaining > 0 && page.missions.is_empty())
        || !page.missions.iter().all(|doc| opened.owns_doc(doc))
    {
        return Err(error(Status::BAD_GATEWAY, "Invalid Mission inventory"));
    }
    Ok((opened, page))
}
