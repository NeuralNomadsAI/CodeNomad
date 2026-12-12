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
    let (opened, output) = call_rpc(app, wid, "inventory", json!({ "view": view, "offset": offset }), false).await?;
    let page: Inventory =
        serde_json::from_value(output).map_err(|_| error(Status::BAD_GATEWAY, "Malformed Mission inventory"))?;
    let remaining = page.total.saturating_sub(offset);
    if page.order.len() != 43
        || page.missions.len() > remaining
        || (remaining > 0 && page.missions.is_empty())
        || !page.missions.iter().all(|doc| opened.owns_doc(doc))
    {
        return Err(error(Status::BAD_GATEWAY, "Invalid Mission inventory"));
    }
    Ok((opened, page))
}

/// Calendar edits and the unpaged HTTP list require a complete, single-revision inventory.
pub(super) async fn all(app: &App, wid: &str, view: &str) -> Result<(OpenedWorkspace, Vec<Value>), Error> {
    let (opened, mut first) = page(app, wid, view, 0).await?;
    while first.missions.len() < first.total {
        let (_, next) = page(app, wid, view, first.missions.len()).await?;
        opened.verify_fence(app, wid)?;
        if next.order != first.order || next.total != first.total || !next.missions.iter().all(|d| opened.owns_doc(d)) {
            return Err(error(Status::CONFLICT, "Mission inventory changed"));
        }
        first.missions.extend(next.missions);
    }
    Ok((opened, first.missions))
}
