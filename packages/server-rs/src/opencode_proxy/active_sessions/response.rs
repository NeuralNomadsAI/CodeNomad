//! Final pre-status fence verification, JSON pagination annotation, revocation-guarded body
//! streaming, and `CancelWrite` abort future assembly for `GET /api/session/active`.
use std::{
    collections::HashSet,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use axum::{
    body::{Body, Bytes},
    http::header,
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};

use super::{
    ActiveContext, budgets::should_batch, catalogue::ScopeQuery, invalidate_cursor_at_or_after, paged,
    publish::PublicationResult, record_earliest, scan::ScanResult, watcher::ActiveCheckoutGuard,
};
use crate::{
    Error,
    opencode::upstream_error,
    worktrees::{OwnedProof, ownership::DirectoryAuthority},
};

pub(super) fn build_active_response(
    ctx: ActiveContext,
    mut native: Value,
    prefix_cursor_guard: Option<(String, u64)>,
    mut scan: ScanResult,
    publication: PublicationResult,
) -> Result<Response, Error> {
    let published_sids = verify_publication_fences(&ctx, prefix_cursor_guard.as_ref(), &mut scan, &publication)?;

    if ctx.active_paginated {
        native["paginated"] = json!(true);
    }
    if scan.had_unresolved {
        native["incomplete"] = json!(true);
    }
    if let Some(sid) = scan.cursor_sid {
        let cursor_prefix_rev =
            prefix_cursor_guard.as_ref().map_or(scan.scan_placement_rev, |(_, r)| (*r).min(scan.scan_placement_rev));
        native["nextCursor"] = json!(ctx.app.issue_active_cursor(ctx.workspace.id, sid, cursor_prefix_rev));
    }

    let mut linked_authorities = Vec::new();
    let mut final_proofs: Vec<OwnedProof> = Vec::new();
    let mut final_placements: Vec<(String, String)> = Vec::with_capacity(scan.owned_proofs.len());
    for (sid, proof) in &scan.owned_proofs {
        if let Some(authority) = proof.authority()
            && !linked_authorities.contains(&authority)
        {
            linked_authorities.push(authority);
        }
        if !final_proofs.iter().any(|existing| existing.same_authority(proof)) {
            final_proofs.push(proof.clone());
        }
        final_placements.push((sid.clone(), proof.directory().to_owned()));
    }

    let payload = Bytes::from(serde_json::to_vec(&native).map_err(|_| upstream_error())?);
    let content_length = axum::http::HeaderValue::from(payload.len());
    let body = build_guarded_body(
        &ctx,
        &linked_authorities,
        &published_sids,
        publication.publication_guard.as_ref(),
        publication.final_placement_rev,
        payload,
    );
    let write_abort = build_write_abort(
        &ctx,
        publication.publication_guard,
        publication.final_placement_rev,
        published_sids,
        linked_authorities,
        final_proofs,
        final_placements,
        scan.catalogue_placed,
        scan.batch.scope(),
    );

    let mut out = (
        [
            (header::CONTENT_TYPE, axum::http::HeaderValue::from_static("application/json")),
            (header::CONTENT_LENGTH, content_length),
        ],
        body,
    )
        .into_response();
    out.extensions_mut().insert(crate::shared::CancelWrite::new(write_abort));
    Ok(out)
}

fn verify_publication_fences(
    ctx: &ActiveContext,
    prefix_cursor_guard: Option<&(String, u64)>,
    scan: &mut ScanResult,
    publication: &PublicationResult,
) -> Result<Vec<String>, Error> {
    ctx.ensure_live()?;
    let published_sids: Vec<String> = scan.owned_proofs.keys().cloned().collect();
    if ctx.app.session_placement_changed_since(publication.final_placement_rev, &published_sids) {
        return Err(upstream_error());
    }
    if let Some((after_sid, prefix_rev)) = prefix_cursor_guard
        && ctx.app.session_placement_changed_at_or_before(*prefix_rev, after_sid)
    {
        scan.had_unresolved = true;
    }
    if !scan.foreign_ids.is_empty() && ctx.app.session_placement_changed_since(scan.foreign_rev, &scan.foreign_ids) {
        if !ctx.active_paginated {
            return Err(upstream_error());
        }
        let changed = ctx.app.session_placement_changed_ids(scan.foreign_rev, &scan.foreign_ids);
        if let Some(min_sid) = changed.into_iter().min() {
            scan.had_unresolved = true;
            invalidate_cursor_at_or_after(&mut scan.cursor_sid, Some(min_sid.as_str()));
        }
    }
    if !publication.omitted_after_recheck.is_empty() {
        let mut min_changed_omitted: Option<String> = None;
        for (sid, omitted_rev) in &publication.omitted_after_recheck {
            if ctx.app.session_placement_changed_since(*omitted_rev, std::slice::from_ref(sid)) {
                if !ctx.active_paginated {
                    return Err(upstream_error());
                }
                record_earliest(&mut min_changed_omitted, sid.clone());
            }
        }
        if let Some(min_sid) = min_changed_omitted {
            scan.had_unresolved = true;
            invalidate_cursor_at_or_after(&mut scan.cursor_sid, Some(min_sid.as_str()));
        }
    }
    if scan.owned_proofs.values().any(|proof| proof.authority().is_some_and(|authority| !authority.current(&ctx.app))) {
        return Err(upstream_error());
    }
    if publication.publication_guard.as_ref().is_some_and(ActiveCheckoutGuard::is_tripped) {
        return Err(upstream_error());
    }
    // Non-paginated callers (Solid UI / blank-session cleanup) require a complete map or an error.
    if !ctx.active_paginated && (scan.had_unresolved || scan.cursor_sid.is_some()) {
        return Err(upstream_error());
    }
    Ok(published_sids)
}

/// All budgeted validation finished before selecting HTTP 200; the body stream performs only
/// non-budgeted revocation checks while `CancelWrite` guards stalled writes.
fn build_guarded_body(
    ctx: &ActiveContext,
    linked_authorities: &[DirectoryAuthority],
    published_sids: &[String],
    publication_guard: Option<&ActiveCheckoutGuard>,
    final_placement_rev: u64,
    payload: Bytes,
) -> Body {
    let body_app = ctx.app.clone();
    let body_id = ctx.id.clone();
    let body_ws_id = ctx.workspace.id;
    let body_ws_path = ctx.workspace.path.clone();
    let body_endpoint = ctx.endpoint.clone();
    let body_principal = ctx.principal.clone();
    let body_authorities = linked_authorities.to_vec();
    let body_sids = published_sids.to_vec();
    let body_revoked = publication_guard.map(|g| Arc::clone(&g.revoked));
    let body_fences = publication_guard.map(|g| g.fences.clone()).unwrap_or_default();
    Body::from_stream(async_stream::stream! {
        let revoked_fast = body_principal.live().is_err()
            || !body_app.native.current(&body_endpoint)
            || !body_app
                .workspace(&body_id)
                .is_ok_and(|current| current.id == body_ws_id && current.path == body_ws_path)
            || body_revoked.as_ref().is_some_and(|flag| flag.load(Ordering::Acquire))
            || body_fences.iter().any(|f| !f.load(Ordering::Acquire))
            || body_authorities.iter().any(|authority| !authority.current(&body_app))
            || body_app.session_placement_changed_since(final_placement_rev, &body_sids);
        if revoked_fast {
            yield Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionAborted,
                "active session publication guard revoked",
            ));
            return;
        }
        yield Ok::<_, std::io::Error>(payload);
    })
}

#[allow(clippy::too_many_arguments)]
fn build_write_abort(
    ctx: &ActiveContext,
    publication_guard: Option<ActiveCheckoutGuard>,
    final_placement_rev: u64,
    published_sids: Vec<String>,
    linked_authorities: Vec<DirectoryAuthority>,
    final_proofs: Vec<OwnedProof>,
    final_placements: Vec<(String, String)>,
    catalogue_placed: HashSet<String>,
    batch_scope: Option<&ScopeQuery>,
) -> crate::shared::AbortFuture {
    let base_abort = super::super::stream_abort(
        ctx.app.clone(),
        ctx.workspace.clone(),
        ctx.endpoint.clone(),
        ctx.principal.0.clone(),
    );
    if final_proofs.is_empty() {
        return base_abort;
    }
    let abort_app = ctx.app.clone();
    let abort_endpoint = ctx.endpoint.clone();
    let abort_batch_count = final_placements.iter().filter(|(sid, _)| catalogue_placed.contains(sid)).count();
    let abort_scope = should_batch(ctx.active_paginated, abort_batch_count).then(|| batch_scope.cloned()).flatten();
    let abort_catalogue_placed = catalogue_placed;
    let abort_sids = published_sids;
    let abort_guard = publication_guard;
    Box::pin(async move {
        let checkout_revoked = async {
            let Some(ref guard) = abort_guard else {
                std::future::pending::<()>().await;
                return;
            };
            loop {
                let notified = guard.notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if guard.is_tripped() {
                    return;
                }
                notified.await;
            }
        };
        let authority_revoked = async {
            if linked_authorities.is_empty() {
                std::future::pending::<()>().await;
            }
            loop {
                let notified = abort_app.linked_authority_changed.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if linked_authorities.iter().any(|authority| !authority.current(&abort_app)) {
                    return;
                }
                notified.await;
            }
        };
        let placement_event_revoked = async {
            loop {
                let notified = abort_app.session_placement_changed.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if abort_app.session_placement_changed_since(final_placement_rev, &abort_sids) {
                    return;
                }
                notified.await;
            }
        };
        let proof_and_placement_watch = async {
            const STALLED_RECHECK_INTERVAL: Duration = Duration::from_millis(50);
            loop {
                let proofs_check = final_proofs.clone();
                let app_check = abort_app.clone();
                let all_live =
                    tokio::task::spawn_blocking(move || proofs_check.iter().all(|proof| proof.live(&app_check)))
                        .await
                        .unwrap_or(false);
                if !all_live {
                    return;
                }
                let ok = Box::pin(paged::confirm_placements_batched(
                    &abort_app,
                    &abort_endpoint,
                    abort_scope.as_ref(),
                    &abort_catalogue_placed,
                    &final_placements,
                    false,
                    tokio::time::Instant::now() + Duration::from_secs(10),
                    None,
                    "cancel-watch",
                ))
                .await;
                if !ok {
                    return;
                }
                tokio::time::sleep(STALLED_RECHECK_INTERVAL).await;
            }
        };
        tokio::select! {
            _ = base_abort => {}
            _ = checkout_revoked => {}
            _ = authority_revoked => {}
            _ = placement_event_revoked => {}
            _ = proof_and_placement_watch => {}
        }
    })
}
