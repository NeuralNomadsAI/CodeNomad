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

/// The unpaged HTTP list requires a complete, single-revision inventory.
pub(super) async fn all(app: &App, wid: &str, view: &str) -> Result<(OpenedWorkspace, Vec<Value>), Error> {
    let (opened, mut current) = page(app, wid, view, 0).await?;
    // Retry only the read, never the mutation whose response we are building.
    let mut restarted = false;
    let mut offset = current.missions.len();
    while current.missions.len() < current.total {
        let (_, next) = page(app, wid, view, offset).await?;
        opened.verify_fence(app, wid)?;
        if !next.missions.iter().all(|d| opened.owns_doc(d)) {
            return Err(error(Status::CONFLICT, "Mission ownership changed"));
        }
        if offset == 0 {
            current = next;
        } else if next.order != current.order || next.total != current.total {
            if restarted {
                return Err(error(Status::CONFLICT, "Mission inventory changed"));
            }
            restarted = true;
            offset = 0;
            continue;
        } else {
            current.missions.extend(next.missions);
        }
        offset = current.missions.len();
    }
    Ok((opened, current.missions))
}
