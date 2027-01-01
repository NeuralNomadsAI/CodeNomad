//! Single HTTP worktree-inventory scan execution (cached-proof fast path and cold probe).
use super::super::{
    CatalogueRead, Physical, PrecheckedScan, PrefetchedLocation, RootCheckout, SCAN_TIMEOUT, ScanContext,
    catalogue_in_at_shared, inventory_read, precheck_root, probe_root_checkout_with_pre, start_prefetched_location,
    timing::{Phase, ScanPhases},
};
use super::{CachedRootProof, HttpLane, HttpScanSuccess, HttpSnapshot, adaptive_ttl, next_observation};
use crate::{Error, Workspace};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

pub(super) type HttpScanOutcome =
    Result<HttpScanSuccess, (Error, bool, Option<Arc<crate::opencode_wire::Endpoint>>, u64, Duration)>;

fn scan_err(
    err: Error,
    ep: Option<Arc<crate::opencode_wire::Endpoint>>,
    obs: u64,
    elapsed: Duration,
) -> (Error, bool, Option<Arc<crate::opencode_wire::Endpoint>>, u64, Duration) {
    (err, !crate::diagnostics::is_suppressed(), ep, obs, elapsed)
}

async fn acquire_scan_endpoint<E>(
    ctx: &ScanContext,
    pinned_endpoint: Option<&Arc<crate::opencode_wire::Endpoint>>,
    pre_acquired: Option<Result<Arc<crate::opencode_wire::Endpoint>, E>>,
    deadline: tokio::time::Instant,
    started: Instant,
    phases: &mut ScanPhases,
) -> Result<
    Arc<crate::opencode_wire::Endpoint>,
    (Error, bool, Option<Arc<crate::opencode_wire::Endpoint>>, u64, Duration),
> {
    match pinned_endpoint {
        Some(ep) => {
            if !ctx.native().current(ep) {
                return Err(scan_err(
                    crate::opencode_wire::upstream_error(),
                    Some(Arc::clone(ep)),
                    0,
                    started.elapsed(),
                ));
            }
            Ok(Arc::clone(ep))
        }
        None => {
            let acquired = match pre_acquired {
                Some(res) => res.map_err(|_| ()),
                None => {
                    phases.enter(Phase::Acquire);
                    let res = ctx.native().acquire(deadline).await.map_err(|_| ());
                    phases.leave();
                    res
                }
            };
            acquired.map_err(|_| scan_err(crate::opencode_wire::upstream_error(), None, 0, started.elapsed()))
        }
    }
}

pub(super) async fn run_http_scan(
    ctx: &ScanContext,
    w: &Workspace,
    pinned_endpoint: Option<&Arc<crate::opencode_wire::Endpoint>>,
    lane: HttpLane,
    prechecked_local: Option<&Arc<Physical>>,
    cached_proof: Option<CachedRootProof>,
    force_fresh: bool,
) -> HttpScanOutcome {
    let started = Instant::now();
    let read = if lane == HttpLane::Registered { CatalogueRead::Registered } else { CatalogueRead::Refresh };
    let source = if lane == HttpLane::Registered { "http-registered" } else { "http-discovery" };
    let mut phases = ScanPhases::new(source, read.label(), w.id);
    let out = crate::git_exec::with_timing(
        phases.git.clone(),
        Box::pin(async {
            let deadline = tokio::time::Instant::now() + SCAN_TIMEOUT;
            if prechecked_local.is_none()
                && let Some(proof) = cached_proof
            {
                phases.enter(Phase::ProbeRoot);
                let proof_check = proof.clone();
                let opened = w.path.clone();
                let live =
                    tokio::time::timeout_at(deadline, inventory_read(move || proof_check.verify_live_sync(&opened)))
                        .await
                        .ok()
                        .and_then(Result::ok)
                        .unwrap_or(false);
                phases.leave();
                if live {
                    let endpoint =
                        acquire_scan_endpoint::<()>(ctx, pinned_endpoint, None, deadline, started, &mut phases).await?;
                    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                    if remaining.is_zero() {
                        phases.timed_out = true;
                        return Err(scan_err(
                            crate::opencode_wire::upstream_error(),
                            Some(endpoint),
                            0,
                            started.elapsed(),
                        ));
                    }
                    match Box::pin(catalogue_in_at_shared(
                        ctx,
                        w,
                        read,
                        true,
                        &endpoint,
                        remaining,
                        Some(PrecheckedScan::from_proof(&proof)),
                        None,
                        force_fresh,
                        false,
                        &mut phases,
                    ))
                    .await
                    {
                        Ok((cat, root_proof, at, scan_duration, observed_epoch)) => {
                            return Ok(HttpScanSuccess {
                                observation: cat.observation,
                                snapshot: HttpSnapshot::Git(cat),
                                endpoint: Some(endpoint),
                                observed_epoch,
                                git_probed: Some(true),
                                root_proof,
                                at,
                                ttl: adaptive_ttl(scan_duration),
                            });
                        }
                        Err(((status, body, _), ep, obs, elapsed))
                            if crate::git_exec::is_missing_git(&(status, axum::Json(body.clone()))) =>
                        {
                            let _ = (ep, obs, elapsed);
                        }
                        Err(((status, body, recorded), ep, obs, elapsed)) => {
                            return Err(((status, axum::Json(body)), recorded, ep, obs, elapsed));
                        }
                    }
                }
            }
            let root_observation = next_observation();
            let mut prechecked = None;
            if let Some(local) = prechecked_local {
                phases.enter(Phase::ProbeRoot);
                let local_check = Arc::clone(local);
                let opened = w.path.clone();
                let still_live =
                    tokio::time::timeout_at(deadline, inventory_read(move || local_check.live_for(&opened)))
                        .await
                        .ok()
                        .and_then(Result::ok)
                        .unwrap_or(false);
                phases.leave();
                if still_live {
                    prechecked = Some(Ok(RootCheckout::Git(Ok(Box::new((**local).clone())))));
                }
            }
            let (probed, pre_acquired, prefetched_location) = if let Some(res) = prechecked {
                (Ok(res), None, None)
            } else {
                phases.enter(Phase::ProbeRoot);
                let pre = match tokio::time::timeout_at(deadline, precheck_root(w)).await {
                    Ok(Ok(pre)) => pre,
                    Ok(Err(err)) => {
                        phases.leave();
                        return Err(scan_err(err, None, 0, started.elapsed()));
                    }
                    Err(_) => {
                        phases.leave();
                        phases.timed_out = true;
                        return Err(scan_err(crate::opencode_wire::upstream_error(), None, 0, started.elapsed()));
                    }
                };
                if let Some(ep) = pinned_endpoint
                    && pre.is_some()
                    && ctx.native().current(ep)
                    && let Some(mut loc_fut) = start_prefetched_location(ctx, w, ep, deadline, &phases)
                {
                    let mut probe_fut =
                        Box::pin(tokio::time::timeout_at(deadline, probe_root_checkout_with_pre(w, pre)));
                    enum Stage<P, L> {
                        Probed(P),
                        Located(L),
                    }
                    let stage = tokio::select! {
                        biased;
                        probed = &mut probe_fut => Stage::Probed(probed),
                        loc = &mut loc_fut => Stage::Located(loc),
                    };
                    let (probed, loc_res) = match stage {
                        Stage::Probed(probed) => (probed, None),
                        Stage::Located(loc) => (probe_fut.await, Some(loc)),
                    };
                    phases.leave();
                    let prefetched = if matches!(probed, Ok(Ok(RootCheckout::Git(Ok(_))))) && ctx.native().current(ep) {
                        Some(match loc_res {
                            Some(res) => PrefetchedLocation::Done(res),
                            None => PrefetchedLocation::InFlight(loc_fut),
                        })
                    } else {
                        None
                    };
                    (probed, None, prefetched)
                } else if pinned_endpoint.is_none()
                    && ctx.native().endpoint().is_some_and(|ep| ctx.native().current(&ep))
                {
                    let can_prefetch_location = pre.is_some();
                    let mut probe_fut =
                        Box::pin(tokio::time::timeout_at(deadline, probe_root_checkout_with_pre(w, pre)));
                    let mut acquire_fut = ctx.native().acquire(deadline);
                    enum Stage1<P, A> {
                        Probed(P),
                        Acquired(A),
                    }
                    let stage1 = tokio::select! {
                        biased;
                        probed = &mut probe_fut => Stage1::Probed(probed),
                        acquired = &mut acquire_fut => Stage1::Acquired(acquired),
                    };
                    match stage1 {
                        Stage1::Probed(probed) => {
                            phases.leave();
                            let pre_acquired = match &probed {
                                Ok(Ok(RootCheckout::Git(Ok(_)))) => {
                                    phases.enter(Phase::Acquire);
                                    let res = acquire_fut.await;
                                    phases.leave();
                                    Some(res)
                                }
                                _ => None,
                            };
                            (probed, pre_acquired, None)
                        }
                        Stage1::Acquired(Ok(ep)) => {
                            let spec_loc = if can_prefetch_location && ctx.native().current(&ep) {
                                start_prefetched_location(ctx, w, &ep, deadline, &phases)
                            } else {
                                None
                            };
                            if let Some(mut loc_fut) = spec_loc {
                                enum Stage2<P, L> {
                                    Probed(P),
                                    Located(L),
                                }
                                let stage2 = tokio::select! {
                                    biased;
                                    probed = &mut probe_fut => Stage2::Probed(probed),
                                    loc = &mut loc_fut => Stage2::Located(loc),
                                };
                                let (probed, loc_res) = match stage2 {
                                    Stage2::Probed(probed) => (probed, None),
                                    Stage2::Located(loc) => (probe_fut.await, Some(loc)),
                                };
                                phases.leave();
                                let keep =
                                    matches!(probed, Ok(Ok(RootCheckout::Git(Ok(_))))) && ctx.native().current(&ep);
                                let prefetched = if keep {
                                    Some(match loc_res {
                                        Some(res) => PrefetchedLocation::Done(res),
                                        None => PrefetchedLocation::InFlight(loc_fut),
                                    })
                                } else {
                                    None
                                };
                                let pre_acquired = if keep { Some(Ok(ep)) } else { None };
                                (probed, pre_acquired, prefetched)
                            } else {
                                let probed = probe_fut.await;
                                phases.leave();
                                let pre_acquired = match &probed {
                                    Ok(Ok(RootCheckout::Git(Ok(_)))) if ctx.native().current(&ep) => Some(Ok(ep)),
                                    _ => None,
                                };
                                (probed, pre_acquired, None)
                            }
                        }
                        Stage1::Acquired(Err(err)) => {
                            let probed = probe_fut.await;
                            phases.leave();
                            let pre_acquired = match &probed {
                                Ok(Ok(RootCheckout::Git(Ok(_)))) => Some(Err(err)),
                                _ => None,
                            };
                            (probed, pre_acquired, None)
                        }
                    }
                } else {
                    let probed =
                        tokio::time::timeout_at(deadline, Box::pin(probe_root_checkout_with_pre(w, pre))).await;
                    phases.leave();
                    (probed, None, None)
                }
            };
            let probed = match probed {
                Ok(res) => res,
                Err(_) => {
                    phases.timed_out = true;
                    return Err(scan_err(crate::opencode_wire::upstream_error(), None, 0, started.elapsed()));
                }
            };
            let non_git = |snapshot, git_probed| {
                let elapsed = started.elapsed();
                Ok(HttpScanSuccess {
                    snapshot,
                    endpoint: None,
                    observation: root_observation,
                    observed_epoch: 0,
                    git_probed,
                    root_proof: None,
                    at: Instant::now(),
                    ttl: adaptive_ttl(elapsed),
                })
            };
            match probed {
                Err(err) => Err(scan_err(err, None, 0, started.elapsed())),
                Ok(RootCheckout::FallbackNonGit) if lane == HttpLane::Registered => {
                    Err(scan_err(crate::opencode_wire::upstream_error(), None, 0, started.elapsed()))
                }
                Ok(RootCheckout::NonGit) => non_git(HttpSnapshot::NonGit, Some(true)),
                Ok(RootCheckout::FallbackNonGit) => non_git(HttpSnapshot::NonGit, None),
                Ok(RootCheckout::MissingGit) => non_git(HttpSnapshot::MissingGit, Some(false)),
                Ok(RootCheckout::Git(Err(err))) => Err(scan_err(err, None, 0, started.elapsed())),
                Ok(RootCheckout::Git(Ok(local))) => {
                    let endpoint =
                        acquire_scan_endpoint(ctx, pinned_endpoint, pre_acquired, deadline, started, &mut phases)
                            .await?;
                    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                    if remaining.is_zero() {
                        phases.timed_out = true;
                        return Err(scan_err(
                            crate::opencode_wire::upstream_error(),
                            Some(endpoint),
                            0,
                            started.elapsed(),
                        ));
                    }
                    match Box::pin(catalogue_in_at_shared(
                        ctx,
                        w,
                        read,
                        true,
                        &endpoint,
                        remaining,
                        Some(PrecheckedScan::local_only(*local)),
                        prefetched_location,
                        force_fresh,
                        false,
                        &mut phases,
                    ))
                    .await
                    {
                        Ok((cat, root_proof, at, scan_duration, observed_epoch)) => Ok(HttpScanSuccess {
                            observation: cat.observation,
                            snapshot: HttpSnapshot::Git(cat),
                            endpoint: Some(endpoint),
                            observed_epoch,
                            git_probed: Some(true),
                            root_proof,
                            at,
                            ttl: adaptive_ttl(scan_duration),
                        }),
                        Err(((status, body, recorded), ep, obs, elapsed)) => {
                            Err(((status, axum::Json(body)), recorded, ep, obs, elapsed))
                        }
                    }
                }
            }
        }),
    )
    .await;
    phases.finish(if out.is_ok() {
        "ok"
    } else if phases.timed_out {
        "timeout"
    } else {
        "err"
    });
    crate::bench::trace_elapsed("http-worktree-inventory", started);
    out
}
