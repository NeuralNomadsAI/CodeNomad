//! Step 4 placement recheck for surviving active sessions when placement revisions change before
//! publication.
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use axum::http::StatusCode as Status;
use futures_util::{StreamExt, stream};
use serde_json::Value;

use super::{
    ActiveContext,
    budgets::{POINT_READ_CONCURRENCY, should_batch},
    invalidate_cursor_at_or_after, paged, record_earliest,
    scan::ScanResult,
};
use crate::{
    Error, not_found,
    opencode::{proof_read::ProofReadBudget, session_location_before, upstream_error},
    worktrees::OwnedProof,
};

enum PlacementRecheck {
    Same,
    MovedWithin(OwnedProof),
    MovedOrGone,
    Uncertain,
}

pub(super) async fn recheck_owned_placements(
    ctx: &ActiveContext,
    scan: &mut ScanResult,
    active: &mut serde_json::Map<String, Value>,
    final_placement_rev: &mut u64,
    omitted_after_recheck: &mut HashMap<String, u64>,
) -> Result<(), Error> {
    let ScanResult {
        batch,
        placement_points,
        owned_proofs,
        had_unresolved,
        cursor_sid,
        earliest_unresolved_foreign,
        ..
    } = scan;
    let placement_points: &ProofReadBudget = placement_points;

    for pass in 0..2 {
        *final_placement_rev = ctx.app.session_placement_snapshot();
        let pass_rev = *final_placement_rev;
        let mut placement_targets: Vec<(String, String)> =
            owned_proofs.iter().map(|(sid, proof)| (sid.clone(), proof.directory().to_owned())).collect();
        placement_targets.sort_by(|a, b| a.0.cmp(&b.0));
        let target_sids: Vec<String> = placement_targets.iter().map(|(sid, _)| sid.clone()).collect();
        let mut last_rechecked: Option<String> = None;
        let mut recheck_timed_out = false;
        let batch_recheck = fetch_recheck_batch(ctx, batch, &target_sids).await?;
        {
            let batch_locations = &batch_recheck.locations;
            let root_local = batch.root_local();
            let mut rechecks = stream::iter(placement_targets.into_iter().map(|(sid, expected_dir)| {
                recheck_single_placement(ctx, placement_points, batch_locations, root_local.clone(), sid, expected_dir)
            }))
            .buffered(POINT_READ_CONCURRENCY);
            let mut ws_closed_fut = Box::pin(ctx.app.wait_workspace_closed(&ctx.workspace));
            loop {
                tokio::select! {
                    biased;
                    _ = ctx.principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
                    _ = ctx.app.native.wait_retired(&ctx.endpoint) => return Err(upstream_error()),
                    _ = &mut ws_closed_fut => return Err(not_found()),
                    step = tokio::time::timeout_at(ctx.deadlines.placement, rechecks.next()) => match step {
                        Ok(Some((sid, PlacementRecheck::Same))) => {
                            last_rechecked = Some(sid);
                        }
                        Ok(Some((sid, PlacementRecheck::MovedWithin(new_proof)))) => {
                            last_rechecked = Some(sid.clone());
                            owned_proofs.insert(sid, new_proof);
                        }
                        Ok(Some((sid, PlacementRecheck::MovedOrGone))) => {
                            last_rechecked = Some(sid.clone());
                            owned_proofs.remove(&sid);
                            active.remove(&sid);
                            omitted_after_recheck.insert(sid, pass_rev);
                        }
                        Ok(Some((sid, PlacementRecheck::Uncertain))) => {
                            last_rechecked = Some(sid.clone());
                            owned_proofs.remove(&sid);
                            active.remove(&sid);
                            *had_unresolved = true;
                            record_earliest(earliest_unresolved_foreign, sid);
                        }
                        Ok(None) => break,
                        Err(_) => {
                            recheck_timed_out = true;
                            break;
                        }
                    },
                }
            }
        }
        if recheck_timed_out {
            if !ctx.active_paginated {
                return Err(upstream_error());
            }
            let Some(checkpoint) = last_rechecked else {
                return Err(upstream_error());
            };
            owned_proofs.retain(|sid, _| sid.as_str() <= checkpoint.as_str());
            active.retain(|sid, _| sid.as_str() <= checkpoint.as_str());
            *cursor_sid = Some(checkpoint);
            invalidate_cursor_at_or_after(cursor_sid, earliest_unresolved_foreign.as_deref());
            break;
        }
        if owned_proofs.is_empty() || !ctx.app.session_placement_changed_since(*final_placement_rev, &target_sids) {
            break;
        }
        if pass == 1 {
            return Err(upstream_error());
        }
    }
    Ok(())
}

async fn fetch_recheck_batch(
    ctx: &ActiveContext,
    batch: &paged::BatchPlacement,
    target_sids: &[String],
) -> Result<paged::LocationLookup, Error> {
    let Some(scope) = batch.scope() else {
        return Ok(paged::LocationLookup::default());
    };
    let target_set: HashSet<&str> =
        target_sids.iter().filter(|sid| batch.has_placement(sid)).map(String::as_str).collect();
    if target_set.is_empty() || !should_batch(ctx.active_paginated, target_set.len()) {
        return Ok(paged::LocationLookup::default());
    }
    let res = tokio::select! {
        biased;
        _ = ctx.principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
        _ = ctx.app.native.wait_retired(&ctx.endpoint) => return Err(upstream_error()),
        _ = ctx.app.wait_workspace_closed(&ctx.workspace) => return Err(not_found()),
        res = Box::pin(paged::lookup_locations(
            &ctx.app,
            &ctx.endpoint,
            scope,
            &target_set,
            ctx.deadlines.placement,
            "recheck",
        )) => res,
    };
    Ok(res)
}

async fn recheck_single_placement(
    ctx: &ActiveContext,
    proof_budget: &ProofReadBudget,
    batch_locations: &HashMap<String, Option<String>>,
    root_local: Option<Arc<crate::worktrees::Physical>>,
    sid: String,
    expected_dir: String,
) -> (String, PlacementRecheck) {
    let status = if let Some(loc) = batch_locations.get(&sid) {
        match loc.as_deref() {
            Some(dir) if dir == expected_dir => PlacementRecheck::Same,
            Some(new_dir) => {
                match crate::worktrees::owns_proof_registered_first_with_local(
                    &ctx.app,
                    &ctx.workspace,
                    new_dir,
                    root_local,
                )
                .await
                {
                    Ok(Some(proof)) => PlacementRecheck::MovedWithin(proof),
                    Ok(None) => PlacementRecheck::MovedOrGone,
                    Err(()) => PlacementRecheck::Uncertain,
                }
            }
            None => PlacementRecheck::MovedOrGone,
        }
    } else {
        match session_location_before(&ctx.app, &ctx.endpoint, &sid, proof_budget).await {
            Ok(Some(dir)) if dir == expected_dir => PlacementRecheck::Same,
            Ok(Some(new_dir)) => match crate::worktrees::owns_proof(&ctx.app, &ctx.workspace, &new_dir).await {
                Ok(Some(proof)) => PlacementRecheck::MovedWithin(proof),
                Ok(None) => PlacementRecheck::MovedOrGone,
                Err(()) => PlacementRecheck::Uncertain,
            },
            Ok(None) => PlacementRecheck::MovedOrGone,
            Err(err) if err.0 == Status::NOT_FOUND => PlacementRecheck::MovedOrGone,
            Err(_) => PlacementRecheck::Uncertain,
        }
    };
    (sid, status)
}
