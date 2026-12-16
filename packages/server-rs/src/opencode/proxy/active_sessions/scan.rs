//! Initial classification of active sessions via bounded catalogue batching, per-ID fallback,
//! failed-lookup catalogue verification, and foreign-move rechecking.
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use axum::http::StatusCode as Status;
use futures_util::{StreamExt, stream};
use tokio::time::Instant;

use super::{
    ActiveContext,
    budgets::{ACTIVE_SCOPED_FALLBACK_RESERVE, PAGINATED_PAGE_LIMIT, POINT_READ_CONCURRENCY, should_batch},
    catalogue, invalidate_cursor_at_or_after, paged, record_earliest,
};
use crate::{
    Error, not_found,
    opencode::{
        SessionLocationError, proof_read::ProofReadBudget, session_location_before, session_location_checked,
        upstream_error,
    },
    worktrees::OwnedProof,
};

pub(super) struct ScanResult {
    pub(super) batch: paged::BatchPlacement,
    pub(super) catalogue_placed: HashSet<String>,
    pub(super) scan_placement_rev: u64,
    pub(super) foreign_rev: u64,
    pub(super) placement_points: ProofReadBudget,
    pub(super) owned_proofs: HashMap<String, OwnedProof>,
    pub(super) foreign_ids: Vec<String>,
    pub(super) had_unresolved: bool,
    pub(super) cursor_sid: Option<String>,
    pub(super) earliest_unresolved_foreign: Option<String>,
}

enum ActiveOutcome {
    Owned(OwnedProof),
    Foreign,
    LookupFailed,
    Unattempted,
    Uncertain,
}

struct ScanWindows {
    fallback_reserve: Duration,
    scan_deadline: Instant,
    filter_points: ProofReadBudget,
    placement_points: ProofReadBudget,
}

struct InitialPass {
    owned_proofs: HashMap<String, OwnedProof>,
    foreign_ids: Vec<String>,
    failed_lookup_ids: Vec<String>,
    had_unresolved: bool,
    cursor_sid: Option<String>,
}

pub(super) async fn classify_active_sessions(
    ctx: &ActiveContext,
    ids: &[String],
    had_unresolved: bool,
) -> Result<ScanResult, Error> {
    // Capture the placement revision BEFORE classification so sessions that start foreign and
    // move into this workspace mid-scan cannot be silently omitted or skipped past a cursor.
    let scan_placement_rev = ctx.app.session_placement_snapshot();
    let mut foreign_rev = scan_placement_rev;
    let remaining = ctx.deadlines.filter.saturating_duration_since(Instant::now());
    let fallback_reserve = ACTIVE_SCOPED_FALLBACK_RESERVE.min(remaining / 4);
    let scan_deadline = ctx.deadlines.filter - fallback_reserve;
    // Let buffered lookups classify a point timeout before cutting off the scan itself.
    let filter_points = ctx.proof_budget.capped(scan_deadline - fallback_reserve / 8);
    let placement_points = ctx.proof_budget.capped(ctx.deadlines.placement);
    let windows = ScanWindows { fallback_reserve, scan_deadline, filter_points, placement_points };

    let batch = run_batch_placement(ctx, ids, &windows).await?;
    let catalogue_placed = batch.placed_ids();
    let mut pass = scan_ids(ctx, ids, &batch, &windows, had_unresolved).await?;

    // Establish whether a failed lookup belonged here before spending the placement recheck reserve.
    resolve_failed_lookups(ctx, &mut pass).await?;

    // Recheck any session initially classified as foreign whose placement changed during the
    // scan so a move INTO this workspace never produces a false-complete omission or advances
    // a paginated cursor past an unresolved ID.
    let earliest_unresolved_foreign =
        recheck_changed_foreign_ids(ctx, &windows.placement_points, &mut foreign_rev, &mut pass).await?;

    Ok(ScanResult {
        batch,
        catalogue_placed,
        scan_placement_rev,
        foreign_rev,
        placement_points: windows.placement_points,
        owned_proofs: pass.owned_proofs,
        foreign_ids: pass.foreign_ids,
        had_unresolved: pass.had_unresolved,
        cursor_sid: pass.cursor_sid,
        earliest_unresolved_foreign,
    })
}

async fn run_batch_placement(
    ctx: &ActiveContext,
    ids: &[String],
    windows: &ScanWindows,
) -> Result<paged::BatchPlacement, Error> {
    let batch = if !ids.is_empty() && should_batch(ctx.active_paginated, ids.len()) {
        // Reserve margin before `filter_points.deadline` so an unplaced `ids[0]` (for example a
        // `projectID: "global"` session) still has time for its point read if `batch_place` stalls.
        let point_window = windows.filter_points.deadline.saturating_duration_since(Instant::now());
        let batch_margin = windows.fallback_reserve.min(point_window / 3);
        let batch_deadline = windows.filter_points.deadline - batch_margin;
        tokio::select! {
            biased;
            _ = ctx.principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
            _ = ctx.app.native.wait_retired(&ctx.endpoint) => return Err(upstream_error()),
            _ = ctx.app.wait_workspace_closed(&ctx.workspace) => return Err(not_found()),
            res = Box::pin(paged::batch_place(
                &ctx.app,
                &ctx.workspace,
                &ctx.endpoint,
                ids,
                batch_deadline,
                ctx.active_paginated.then_some(ctx.deadlines.page_budget),
            )) => res,
        }
    } else {
        paged::BatchPlacement::default()
    };
    #[cfg(test)]
    if ctx.active_paginated && super::budgets::after_batch_past_filter_points(ctx.workspace.id) {
        let target = windows.filter_points.deadline
            + windows.scan_deadline.saturating_duration_since(windows.filter_points.deadline) / 2;
        tokio::time::sleep_until(target).await;
    }
    Ok(batch)
}

async fn scan_ids(
    ctx: &ActiveContext,
    ids: &[String],
    batch: &paged::BatchPlacement,
    windows: &ScanWindows,
    mut had_unresolved: bool,
) -> Result<InitialPass, Error> {
    let mut page_deadline = windows.scan_deadline;
    let mut page_budget_armed = false;
    if ctx.active_paginated
        && ids.first().is_some_and(|first| batch.resolved(first).is_some())
        && let Some(armed) = batch.armed_deadline()
    {
        page_budget_armed = true;
        page_deadline = page_deadline.min(armed);
    }
    let initial_page_budget_armed = page_budget_armed;
    let initial_page_deadline = page_deadline;

    let total_ids = ids.len();
    let mut checked_count = 0usize;
    let mut owned_proofs: HashMap<String, OwnedProof> = HashMap::new();
    let mut foreign_ids: Vec<String> = Vec::new();
    let mut failed_lookup_ids: Vec<String> = Vec::new();
    let mut cursor_sid: Option<String> = None;
    let mut last_checked: Option<String> = None;

    let dir_proofs = paged::DirProofCache::default();
    {
        let dir_proofs = &dir_proofs;
        let proof_budget = &windows.filter_points;
        let mut checks = stream::iter(ids.iter().cloned().map(|sid| async move {
            if let Some(outcome) = batch.resolved(&sid) {
                let mapped = match outcome {
                    paged::BatchOutcome::Owned(proof) => ActiveOutcome::Owned(proof),
                    paged::BatchOutcome::Foreign => ActiveOutcome::Foreign,
                    paged::BatchOutcome::Uncertain => ActiveOutcome::Uncertain,
                };
                return (sid, mapped);
            }
            if initial_page_budget_armed && Instant::now() >= initial_page_deadline {
                std::future::pending::<()>().await;
            }
            let outcome = match session_location_checked(&ctx.app, &ctx.endpoint, &sid, proof_budget).await {
                Ok(Some(dir)) => match dir_proofs.resolve(&ctx.app, &ctx.workspace, dir).await {
                    Ok(Some(proof)) => ActiveOutcome::Owned(proof),
                    Ok(None) => ActiveOutcome::Foreign,
                    Err(()) => ActiveOutcome::Uncertain,
                },
                Ok(None) => ActiveOutcome::Foreign,
                Err(SessionLocationError::NotFound) => ActiveOutcome::Foreign,
                Err(SessionLocationError::Unattempted) => ActiveOutcome::Unattempted,
                Err(SessionLocationError::LookupFailed) => ActiveOutcome::LookupFailed,
            };
            (sid, outcome)
        }))
        .buffered(POINT_READ_CONCURRENCY);
        let mut ws_closed_fut = Box::pin(ctx.app.wait_workspace_closed(&ctx.workspace));
        loop {
            tokio::select! {
                biased;
                _ = ctx.principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
                _ = ctx.app.native.wait_retired(&ctx.endpoint) => return Err(upstream_error()),
                _ = &mut ws_closed_fut => return Err(not_found()),
                step = tokio::time::timeout_at(page_deadline, checks.next()) => match step {
                    Ok(Some((sid, outcome))) => {
                        if matches!(outcome, ActiveOutcome::Unattempted) {
                            if ctx.active_paginated && let Some(last) = last_checked.clone() {
                                cursor_sid = Some(last);
                            } else {
                                had_unresolved = true;
                            }
                            break;
                        }
                        if ctx.active_paginated
                            && matches!(outcome, ActiveOutcome::LookupFailed)
                            && Instant::now() >= windows.filter_points.deadline
                            && let Some(last) = last_checked.clone()
                        {
                            cursor_sid = Some(last);
                            break;
                        }
                        checked_count += 1;
                        if ctx.active_paginated
                            && !page_budget_armed
                            && checked_count >= 1
                            && crate::worktrees::is_inventory_warm(&ctx.app, &ctx.workspace)
                        {
                            page_budget_armed = true;
                            page_deadline = windows.scan_deadline.min(Instant::now() + ctx.deadlines.page_budget);
                        }
                        last_checked = Some(sid.clone());
                        match outcome {
                            ActiveOutcome::Owned(proof) => {
                                owned_proofs.insert(sid.clone(), proof);
                            }
                            ActiveOutcome::Foreign => {
                                foreign_ids.push(sid.clone());
                            }
                            ActiveOutcome::LookupFailed => {
                                failed_lookup_ids.push(sid.clone());
                            }
                            ActiveOutcome::Unattempted | ActiveOutcome::Uncertain => {
                                had_unresolved = true;
                            }
                        }
                        if ctx.active_paginated
                            && owned_proofs.len() >= PAGINATED_PAGE_LIMIT
                            && checked_count < total_ids
                        {
                            cursor_sid = Some(sid);
                            break;
                        }
                    }
                    Ok(None) => break,
                    Err(_) => {
                        if ctx.active_paginated {
                            if let Some(last) = last_checked.clone() {
                                cursor_sid = Some(last);
                            } else {
                                had_unresolved = true;
                            }
                        } else {
                            failed_lookup_ids.extend(ids[checked_count..].iter().cloned());
                        }
                        break;
                    }
                },
            }
        }
    }

    Ok(InitialPass { owned_proofs, foreign_ids, failed_lookup_ids, had_unresolved, cursor_sid })
}

async fn resolve_failed_lookups(ctx: &ActiveContext, pass: &mut InitialPass) -> Result<(), Error> {
    if pass.failed_lookup_ids.is_empty() || pass.had_unresolved {
        return Ok(());
    }
    let failed = std::mem::take(&mut pass.failed_lookup_ids);
    let lookup_result = tokio::select! {
        biased;
        _ = ctx.principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
        _ = ctx.app.native.wait_retired(&ctx.endpoint) => return Err(upstream_error()),
        _ = ctx.app.wait_workspace_closed(&ctx.workspace) => return Err(not_found()),
        res = catalogue::resolve_failed_active_lookups(
            &ctx.app,
            &ctx.workspace,
            &ctx.endpoint,
            &failed,
            ctx.deadlines.filter,
        ) => res,
    };
    if matches!(lookup_result, Ok(false)) {
        pass.foreign_ids.extend(failed);
    } else {
        pass.had_unresolved = true;
        invalidate_cursor_at_or_after(&mut pass.cursor_sid, failed.iter().min().map(String::as_str));
    }
    Ok(())
}

async fn recheck_changed_foreign_ids(
    ctx: &ActiveContext,
    placement_points: &ProofReadBudget,
    foreign_rev: &mut u64,
    pass: &mut InitialPass,
) -> Result<Option<String>, Error> {
    let mut earliest_unresolved_foreign: Option<String> = None;
    if !pass.foreign_ids.is_empty() && ctx.app.session_placement_changed_since(*foreign_rev, &pass.foreign_ids) {
        for attempt in 0..2 {
            let changed = ctx.app.session_placement_changed_ids(*foreign_rev, &pass.foreign_ids);
            if changed.is_empty() {
                break;
            }
            *foreign_rev = ctx.app.session_placement_snapshot();
            let unresolved_in_pass =
                recheck_foreign_pass(ctx, placement_points, &changed, &mut pass.foreign_ids, &mut pass.owned_proofs)
                    .await?;
            if let Some(sid) = unresolved_in_pass {
                if !ctx.active_paginated {
                    return Err(upstream_error());
                }
                pass.had_unresolved = true;
                record_earliest(&mut earliest_unresolved_foreign, sid);
                break;
            }
            if pass.foreign_ids.is_empty() || !ctx.app.session_placement_changed_since(*foreign_rev, &pass.foreign_ids)
            {
                break;
            }
            if attempt == 1 {
                if !ctx.active_paginated {
                    return Err(upstream_error());
                }
                let still_changed = ctx.app.session_placement_changed_ids(*foreign_rev, &pass.foreign_ids);
                if let Some(min_sid) = still_changed.into_iter().min() {
                    pass.had_unresolved = true;
                    record_earliest(&mut earliest_unresolved_foreign, min_sid);
                }
            }
        }
    }
    invalidate_cursor_at_or_after(&mut pass.cursor_sid, earliest_unresolved_foreign.as_deref());
    Ok(earliest_unresolved_foreign)
}

async fn recheck_foreign_pass(
    ctx: &ActiveContext,
    placement_points: &ProofReadBudget,
    changed: &[String],
    foreign_ids: &mut Vec<String>,
    owned_proofs: &mut HashMap<String, OwnedProof>,
) -> Result<Option<String>, Error> {
    let mut unresolved_in_pass: Option<String> = None;
    let mut rechecks = stream::iter(changed.iter().cloned().map(|sid| async move {
        let outcome = match session_location_before(&ctx.app, &ctx.endpoint, &sid, placement_points).await {
            Ok(Some(dir)) => match crate::worktrees::owns_proof(&ctx.app, &ctx.workspace, &dir).await {
                Ok(Some(proof)) => ActiveOutcome::Owned(proof),
                Ok(None) => ActiveOutcome::Foreign,
                Err(()) => ActiveOutcome::Uncertain,
            },
            Ok(None) => ActiveOutcome::Foreign,
            Err(err) if err.0 == Status::NOT_FOUND => ActiveOutcome::Foreign,
            Err(_) => ActiveOutcome::LookupFailed,
        };
        (sid, outcome)
    }))
    .buffered(POINT_READ_CONCURRENCY);
    let mut resolved_ids: HashSet<String> = HashSet::with_capacity(changed.len());
    let mut ws_closed_fut = Box::pin(ctx.app.wait_workspace_closed(&ctx.workspace));
    loop {
        tokio::select! {
            biased;
            _ = ctx.principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
            _ = ctx.app.native.wait_retired(&ctx.endpoint) => return Err(upstream_error()),
            _ = &mut ws_closed_fut => return Err(not_found()),
            step = tokio::time::timeout_at(ctx.deadlines.placement, rechecks.next()) => match step {
                Ok(Some((sid, outcome))) => {
                    resolved_ids.insert(sid.clone());
                    match outcome {
                        ActiveOutcome::Owned(proof) => {
                            foreign_ids.retain(|f| f != &sid);
                            owned_proofs.insert(sid, proof);
                        }
                        ActiveOutcome::Foreign => {}
                        ActiveOutcome::LookupFailed | ActiveOutcome::Unattempted | ActiveOutcome::Uncertain => {
                            record_earliest(&mut unresolved_in_pass, sid);
                        }
                    }
                }
                Ok(None) => break,
                Err(_) => {
                    for pending in changed {
                        if !resolved_ids.contains(pending) {
                            record_earliest(&mut unresolved_in_pass, pending.clone());
                        }
                    }
                    break;
                }
            },
        }
    }
    Ok(unresolved_in_pass)
}
