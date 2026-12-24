//! Live checkout-guard arming, final proof verification, and placement confirmation (Step 5)
//! fused with Step 4 recheck fallback for `GET /api/session/active`.
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use serde_json::Value;
use tokio::time::Instant;

use super::{
    ActiveContext,
    budgets::{run_proof_hook, should_batch},
    catalogue::ScopeQuery,
    invalidate_cursor_at_or_after, paged, recheck, record_earliest,
    scan::ScanResult,
    watcher::ActiveCheckoutGuard,
};
use crate::{Error, not_found, opencode::upstream_error, worktrees::OwnedProof};

pub(super) struct PublicationResult {
    pub(super) final_placement_rev: u64,
    pub(super) omitted_after_recheck: HashMap<String, u64>,
    pub(super) publication_guard: Option<ActiveCheckoutGuard>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConfirmOutcome {
    Confirmed,
    ForwardMismatch,
    ReverseMismatch,
}

enum PublishPassOutcome {
    Done(Option<ActiveCheckoutGuard>),
    RetryWithStep4,
}

/// Final publication checkout & placement guard within `total_deadline` BEFORE selecting the HTTP
/// status. On the calm path (no placement revision change for surviving sessions since Step 2),
/// fuse Step 4 with Step 5 by arming live filesystem watchers and deletion fences, verifying
/// distinct proofs, and confirming authoritative native placement via `confirm-fwd` +
/// `confirm-rev`. If `confirm-fwd` detects a placement divergence (or a placement event arrives
/// before Step 4 has run), drop the provisional guard, fall back to full Step 4 reconciliation
/// (preserving `MovedWithin` and tracking `MovedOrGone` in `omitted_after_recheck`), and retry
/// Step 5 once.
pub(super) async fn guard_publication(
    ctx: &ActiveContext,
    scan: &mut ScanResult,
    active: &mut serde_json::Map<String, Value>,
) -> Result<PublicationResult, Error> {
    let mut final_placement_rev = scan.scan_placement_rev;
    let mut omitted_after_recheck: HashMap<String, u64> = HashMap::new();
    let mut publication_guard: Option<ActiveCheckoutGuard> = None;

    if !scan.owned_proofs.is_empty() {
        let initial_owned_sids: Vec<String> = scan.owned_proofs.keys().cloned().collect();
        let mut run_step4 = ctx.app.session_placement_changed_since(scan.scan_placement_rev, &initial_owned_sids);
        let mut step4_done = false;
        loop {
            if std::mem::take(&mut run_step4) {
                recheck::recheck_owned_placements(
                    ctx,
                    scan,
                    active,
                    &mut final_placement_rev,
                    &mut omitted_after_recheck,
                )
                .await?;
                step4_done = true;
                if scan.owned_proofs.is_empty() {
                    break;
                }
            }
            match arm_and_confirm_publication(ctx, scan, active, final_placement_rev, step4_done).await? {
                PublishPassOutcome::Done(guard) => {
                    publication_guard = guard;
                    break;
                }
                PublishPassOutcome::RetryWithStep4 => {
                    run_step4 = true;
                }
            }
        }
    }

    Ok(PublicationResult { final_placement_rev, omitted_after_recheck, publication_guard })
}

async fn arm_and_confirm_publication(
    ctx: &ActiveContext,
    scan: &mut ScanResult,
    active: &mut serde_json::Map<String, Value>,
    final_placement_rev: u64,
    step4_done: bool,
) -> Result<PublishPassOutcome, Error> {
    let ScanResult {
        batch,
        catalogue_placed,
        owned_proofs,
        had_unresolved,
        cursor_sid,
        earliest_unresolved_foreign,
        ..
    } = scan;

    for _pass in 0..2 {
        // One whose deletion began during this request: its status was read before.
        owned_proofs.retain(|sid, _| !ctx.app.session_being_deleted(sid));
        active.retain(|sid, _| !ctx.app.session_being_deleted(sid));
        let (final_distinct, final_sid_idx) = dedup_owned_proofs(owned_proofs);
        let arm_proofs = final_distinct.clone();
        let guard = tokio::select! {
            biased;
            _ = ctx.principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
            _ = ctx.app.native.wait_retired(&ctx.endpoint) => return Err(upstream_error()),
            _ = ctx.app.wait_workspace_closed(&ctx.workspace) => return Err(not_found()),
            res = tokio::time::timeout_at(ctx.deadlines.total, ActiveCheckoutGuard::arm(arm_proofs)) => res
                .map_err(|_| upstream_error())?
                .map_err(|_| upstream_error())?,
        };
        let final_live = verify_distinct_proofs_live(ctx, final_distinct, Arc::clone(&guard.revoked)).await?;
        let mut removed_any = false;
        active.retain(|sid, _| {
            let live = final_sid_idx.get(sid).and_then(|&idx| final_live.get(idx)).copied().unwrap_or(false);
            if !live {
                owned_proofs.remove(sid);
                *had_unresolved = true;
                removed_any = true;
                record_earliest(earliest_unresolved_foreign, sid.clone());
            }
            live
        });
        if removed_any {
            invalidate_cursor_at_or_after(cursor_sid, earliest_unresolved_foreign.as_deref());
        }
        let mut surviving_targets: Vec<(String, String)> =
            owned_proofs.iter().map(|(sid, proof)| (sid.clone(), proof.directory().to_owned())).collect();
        surviving_targets.sort_by(|a, b| a.0.cmp(&b.0));
        let surviving_sids: Vec<String> = surviving_targets.iter().map(|(sid, _)| sid.clone()).collect();
        if guard.fences_tripped() {
            return Err(upstream_error());
        }
        if ctx.app.session_placement_changed_since(final_placement_rev, &surviving_sids) {
            if !step4_done && Instant::now() < ctx.deadlines.placement {
                drop(guard);
                return Ok(PublishPassOutcome::RetryWithStep4);
            }
            return Err(upstream_error());
        }
        if owned_proofs.is_empty() {
            return Ok(PublishPassOutcome::Done(None));
        }
        if !removed_any && !guard.was_revoked() {
            let confirm_outcome =
                confirm_surviving_placements(ctx, batch.scope(), catalogue_placed, &surviving_targets).await?;
            let placement_changed = ctx.app.session_placement_changed_since(final_placement_rev, &surviving_sids);
            let guard_tripped = guard.is_tripped();
            if confirm_outcome == ConfirmOutcome::Confirmed && !placement_changed && !guard_tripped {
                return Ok(PublishPassOutcome::Done(Some(guard)));
            }
            if !step4_done
                && !guard_tripped
                && Instant::now() < ctx.deadlines.placement
                && (confirm_outcome == ConfirmOutcome::ForwardMismatch || placement_changed)
            {
                drop(guard);
                return Ok(PublishPassOutcome::RetryWithStep4);
            }
            return Err(upstream_error());
        }
        if !ctx.active_paginated {
            return Err(upstream_error());
        }
    }
    Err(upstream_error())
}

fn dedup_owned_proofs(owned_proofs: &HashMap<String, OwnedProof>) -> (Vec<OwnedProof>, HashMap<String, usize>) {
    let mut entries: Vec<(String, OwnedProof)> =
        owned_proofs.iter().map(|(sid, proof)| (sid.clone(), proof.clone())).collect();
    entries.sort_by(|a, b| a.1.directory().cmp(b.1.directory()).then_with(|| a.0.cmp(&b.0)));
    let mut final_distinct: Vec<OwnedProof> = Vec::new();
    let mut final_sid_idx: HashMap<String, usize> = HashMap::with_capacity(entries.len());
    for (sid, proof) in entries {
        let idx = final_distinct.iter().position(|existing| existing.same_authority(&proof)).unwrap_or_else(|| {
            final_distinct.push(proof);
            final_distinct.len() - 1
        });
        final_sid_idx.insert(sid, idx);
    }
    (final_distinct, final_sid_idx)
}

async fn verify_distinct_proofs_live(
    ctx: &ActiveContext,
    final_distinct: Vec<OwnedProof>,
    guard_revoked_check: Arc<AtomicBool>,
) -> Result<Vec<bool>, Error> {
    let app_final = ctx.app.clone();
    let hook_ws_id = ctx.workspace.id;
    let final_live = tokio::select! {
        biased;
        _ = ctx.principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
        _ = ctx.app.native.wait_retired(&ctx.endpoint) => return Err(upstream_error()),
        _ = ctx.app.wait_workspace_closed(&ctx.workspace) => return Err(not_found()),
        res = tokio::time::timeout_at(
            ctx.deadlines.total,
            tokio::task::spawn_blocking(move || {
                let mut live: Vec<bool> = final_distinct
                    .iter()
                    .map(|proof| {
                        run_proof_hook(hook_ws_id, proof.directory());
                        proof.live(&app_final)
                    })
                    .collect();
                let surviving = live.iter().filter(|&&ok| ok).count();
                if surviving > 1 || guard_revoked_check.load(Ordering::Acquire) {
                    for idx in (0..final_distinct.len()).rev() {
                        if live[idx] && !final_distinct[idx].live(&app_final) {
                            live[idx] = false;
                        }
                    }
                }
                live
            }),
        ) => res.map_err(|_| upstream_error())?.map_err(|_| upstream_error())?,
    };
    Ok(final_live)
}

/// Confirms authoritative native placement AFTER watcher arming and filesystem proof verification.
/// Brokered moves/deletes are strictly fenced by `PlacementMutationGuard`; for out-of-band moves
/// directly against the external OpenCode daemon (which exposes no atomic workspace-scoped active
/// snapshot or placement-epoch API; upgrade path: adopt an upstream epoch/snapshot contract), run
/// forward then a separate reverse pass so an earlier session moving while a later session is
/// checked is caught even with a delayed/withheld SSE event.
async fn confirm_surviving_placements(
    ctx: &ActiveContext,
    batch_scope: Option<&ScopeQuery>,
    catalogue_placed: &HashSet<String>,
    surviving_targets: &[(String, String)],
) -> Result<ConfirmOutcome, Error> {
    let confirm_batch_count = surviving_targets.iter().filter(|(sid, _)| catalogue_placed.contains(sid)).count();
    let confirm_scope = should_batch(ctx.active_paginated, confirm_batch_count).then_some(batch_scope).flatten();
    let outcome = tokio::select! {
        biased;
        _ = ctx.principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
        _ = ctx.app.native.wait_retired(&ctx.endpoint) => return Err(upstream_error()),
        _ = ctx.app.wait_workspace_closed(&ctx.workspace) => return Err(not_found()),
        res = tokio::time::timeout_at(ctx.deadlines.total, async {
            if !Box::pin(paged::confirm_placements_batched(
                &ctx.app,
                &ctx.endpoint,
                confirm_scope,
                catalogue_placed,
                surviving_targets,
                false,
                ctx.deadlines.total,
                Some(&ctx.proof_budget),
                "confirm-fwd",
            ))
            .await
            {
                return ConfirmOutcome::ForwardMismatch;
            }
            if surviving_targets.len() > 1
                && !Box::pin(paged::confirm_placements_batched(
                    &ctx.app,
                    &ctx.endpoint,
                    confirm_scope,
                    catalogue_placed,
                    surviving_targets,
                    true,
                    ctx.deadlines.total,
                    Some(&ctx.proof_budget),
                    "confirm-rev",
                ))
                .await
            {
                return ConfirmOutcome::ReverseMismatch;
            }
            ConfirmOutcome::Confirmed
        }) => res.unwrap_or(ConfirmOutcome::ReverseMismatch),
    };
    Ok(outcome)
}
