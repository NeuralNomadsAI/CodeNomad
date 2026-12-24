//! Workspace-scoped filtering, shared end-to-end budgeting, and checkout-revocation publication
//! guards for `GET /api/session/active`.
mod budgets;
mod catalogue;
mod paged;
mod publish;
mod recheck;
mod response;
mod scan;
mod watcher;

use std::sync::Arc;

use axum::{http::StatusCode as Status, response::Response};
use serde_json::Value;

#[cfg(test)]
pub(crate) use budgets::{
    ActiveBudgets, set_test_after_batch_past_filter_points, set_test_budgets, set_test_proof_hook,
};
pub(super) use budgets::{ActiveDeadline, page_query, start_deadline};
#[cfg(test)]
pub(crate) use watcher::shared_watcher;

use crate::{
    Error, Shared, Workspace, error, not_found,
    opencode::{Endpoint, proof_read::ProofReadBudget, read_json, upstream_error},
};

pub(super) struct ActiveContext {
    pub(super) app: Shared,
    pub(super) id: String,
    pub(super) workspace: Workspace,
    pub(super) endpoint: Arc<Endpoint>,
    pub(super) principal: crate::auth_types::Principal,
    pub(super) active_paginated: bool,
    pub(super) deadlines: ActiveDeadline,
    pub(super) proof_budget: ProofReadBudget,
}

impl ActiveContext {
    pub(super) fn ensure_live(&self) -> Result<(), Error> {
        self.principal.live()?;
        if !self.app.native.current(&self.endpoint) {
            return Err(upstream_error());
        }
        if !self
            .app
            .workspace(&self.id)
            .is_ok_and(|current| current.id == self.workspace.id && current.path == self.workspace.path)
        {
            return Err(not_found());
        }
        Ok(())
    }
}

pub(super) fn record_earliest(slot: &mut Option<String>, sid: String) {
    *slot = Some(match slot.take() {
        Some(prev) => prev.min(sid),
        None => sid,
    });
}

pub(super) fn invalidate_cursor_at_or_after(cursor_sid: &mut Option<String>, earliest: Option<&str>) {
    if let (Some(unresolved), Some(cursor)) = (earliest, cursor_sid.as_deref())
        && unresolved <= cursor
    {
        *cursor_sid = None;
    }
}

async fn read_upstream_active(ctx: &ActiveContext, response: reqwest::Response) -> Result<Value, Error> {
    let native: Value = tokio::select! {
        biased;
        _ = ctx.principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
        _ = ctx.app.native.wait_retired(&ctx.endpoint) => return Err(upstream_error()),
        _ = ctx.app.wait_workspace_closed(&ctx.workspace) => return Err(not_found()),
        body = tokio::time::timeout_at(ctx.deadlines.filter, read_json(response, budgets::MAX_PROXY_JSON_BYTES)) => {
            body.map_err(|_| upstream_error())?.map_err(|_| upstream_error())?
        }
    };
    if ctx.active_paginated {
        paged::trace("activity", ctx.deadlines.started);
    }
    Ok(native)
}

fn apply_after_cursor(
    ctx: &ActiveContext,
    active_after: Option<&str>,
    active: &mut serde_json::Map<String, Value>,
    ids: &mut Vec<String>,
) -> Result<(Option<(String, u64)>, bool), Error> {
    let Some(token) = active_after else {
        return Ok((None, false));
    };
    let Some((after, prefix_rev)) = ctx.app.resolve_active_cursor(ctx.workspace.id, token) else {
        return Err(error(Status::BAD_REQUEST, "Invalid active session cursor"));
    };
    let had_unresolved = ctx.app.session_placement_changed_at_or_before(prefix_rev, &after);
    active.retain(|sid, _| sid.as_str() > after.as_str());
    ids.retain(|sid| sid.as_str() > after.as_str());
    Ok((Some((after, prefix_rev)), had_unresolved))
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn handle_active_sessions(
    app: Shared,
    id: String,
    workspace: Workspace,
    endpoint: Arc<Endpoint>,
    principal: crate::auth_types::Principal,
    response: reqwest::Response,
    active_after: Option<String>,
    active_paginated: bool,
    deadlines: ActiveDeadline,
) -> Result<Response, Error> {
    let proof_budget = ProofReadBudget::ending_at(deadlines.total);
    let ctx = ActiveContext { app, id, workspace, endpoint, principal, active_paginated, deadlines, proof_budget };

    // 1. Read upstream response within the shared end-to-end filter deadline.
    let mut native = read_upstream_active(&ctx, response).await?;
    let active = native["data"].as_object_mut().ok_or_else(upstream_error)?;
    let mut ids: Vec<String> = active.keys().cloned().collect();
    ids.sort();
    let (prefix_cursor_guard, had_unresolved) = apply_after_cursor(&ctx, active_after.as_deref(), active, &mut ids)?;

    // A conversation being deleted has no status, and costs the others none.
    ids.retain(|sid| !ctx.app.session_being_deleted(sid));

    // 2. Classify sessions via bounded catalogue batching, per-ID fallback, and foreign recheck.
    let mut scan = scan::classify_active_sessions(&ctx, &ids, had_unresolved).await?;

    active.retain(|sid, _| scan.owned_proofs.contains_key(sid));
    ctx.ensure_live()?;

    // 4 & 5. Final publication checkout & placement guard within `total_deadline` BEFORE selecting
    //    the HTTP status.
    let publication = publish::guard_publication(&ctx, &mut scan, active).await?;

    response::build_active_response(ctx, native, prefix_cursor_guard, scan, publication)
}
