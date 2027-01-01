//! Native worktree refresh, `git worktree list` candidate resolution, and timed catalogue assembly.
use super::{
    Catalogue, CatalogueRead, PrecheckedScan, PrefetchedLocation, REFRESH_TIMEOUT, ROOT_REGISTRATION_MISSING,
    ScanContext, cache, config,
    layout::{Physical, inventory_read},
    remaining_budget,
    root::{Root, catalogue_native, root_at_with_prefetched},
    timing::{Phase, ScanPhases},
    verify,
};
use crate::{
    Error, Workspace,
    worktrees::linked::{native_error, physical_git, silent_native_error},
};
use axum::http::Method;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

async fn refresh_native_worktrees(
    ctx: &ScanContext,
    w: &Workspace,
    endpoint: Option<&Arc<crate::opencode_wire::Endpoint>>,
    project: &str,
    deadline: tokio::time::Instant,
    phases: &mut ScanPhases,
) -> Result<Value, Error> {
    phases.enter(Phase::NativeRefresh);
    let refresh_budget = remaining_budget(deadline)?.min(REFRESH_TIMEOUT);
    let res = catalogue_native(
        ctx,
        w,
        endpoint,
        Method::POST,
        "/api/worktree/refresh",
        &[],
        Some(json!({"projectID": project})),
        16384,
        refresh_budget,
    )
    .await;
    if res.is_ok() {
        phases.leave();
        // Give the SSE bridge task a turn to process any `worktree.updated` emitted by this
        // `POST /api/worktree/refresh`, then record the post-refresh epoch immediately so an
        // error before `GET /api/worktree` cannot self-invalidate and bypass error backoff.
        tokio::task::yield_now().await;
        let observed = cache::advance_refresh_epoch(&ctx.cache, ctx.refresh_flight, ctx.repo_flight.as_ref());
        ctx.observed_epoch.fetch_max(observed, Ordering::Relaxed);
    }
    res
}

async fn git_worktree_list(main_root: &Path) -> Result<(String, Duration), Error> {
    let started = std::time::Instant::now();
    let text =
        crate::git_exec::run_probe(main_root, &["worktree", "list", "--porcelain", "-z"], 4 << 20).await?.ok()?.text();
    Ok((text, started.elapsed()))
}

async fn capture_worktrees_admin(common: &Path) -> super::tree::WorktreesAdminSnapshot {
    let common_owned = common.to_path_buf();
    inventory_read(move || super::tree::WorktreesAdminSnapshot::capture(&common_owned))
        .await
        .unwrap_or_else(|_| super::tree::WorktreesAdminSnapshot::empty(common))
}

async fn resolve_root_and_config(
    ctx: &ScanContext,
    w: &Workspace,
    read: CatalogueRead,
    scoped: bool,
    endpoint: Option<&Arc<crate::opencode_wire::Endpoint>>,
    deadline: tokio::time::Instant,
    prechecked: Option<PrecheckedScan>,
    prefetched: Option<PrefetchedLocation>,
    with_git_list: bool,
    phases: &mut ScanPhases,
) -> Result<
    (Root, config::EffectiveConfig, Option<(String, Duration)>, Option<super::tree::WorktreesAdminSnapshot>),
    Error,
> {
    match prechecked {
        Some(PrecheckedScan { local, main, config: Some(cfg) }) => {
            let root = root_at_with_prefetched(
                ctx,
                w,
                scoped,
                endpoint,
                remaining_budget(deadline)?,
                Some(local),
                main,
                prefetched,
                Some(&mut *phases),
            )
            .await?;
            phases.leave();
            if with_git_list && read == CatalogueRead::Refresh {
                let worktrees_admin = capture_worktrees_admin(&root.main.common).await;
                let git_list_fut =
                    ScanPhases::sibling(Some(phases), Phase::GitWorktreeList, git_worktree_list(&root.main.root));
                let refresh_fut = refresh_native_worktrees(ctx, w, endpoint, &root.project, deadline, phases);
                let (_, git_list) = tokio::try_join!(Box::pin(refresh_fut), Box::pin(git_list_fut))?;
                Ok((root, cfg, Some(git_list), Some(worktrees_admin)))
            } else {
                Ok((root, cfg, None, None))
            }
        }
        Some(PrecheckedScan { local: pre_local, main: pre_main, config: None })
            if !scoped
                || (pre_local.root.starts_with(&ctx.scope)
                    && pre_local.admin.starts_with(&ctx.scope)
                    && pre_local.common.starts_with(&ctx.scope)) =>
        {
            let cfg_root = pre_local.root.clone();
            let cfg_common = pre_local.common.clone();
            let cfg_admin = pre_local.admin.clone();
            let mut config_fut = Box::pin(ScanPhases::sibling(Some(phases), Phase::ConfigBefore, async {
                let started = std::time::Instant::now();
                let cfg = config::EffectiveConfig::load(&cfg_root, &cfg_common, &cfg_admin).await?;
                Ok::<_, Error>((cfg, started.elapsed()))
            }));
            let mut root_fut = Box::pin(root_at_with_prefetched(
                ctx,
                w,
                scoped,
                endpoint,
                remaining_budget(deadline)?,
                Some(pre_local),
                pre_main,
                prefetched,
                Some(&mut *phases),
            ));
            enum First {
                Root(Result<Root, Error>),
                Config(Result<(config::EffectiveConfig, Duration), Error>),
            }
            let first = tokio::select! {
                biased;
                res = &mut root_fut => First::Root(res),
                res = &mut config_fut => First::Config(res),
            };
            match first {
                First::Root(root_res) => {
                    drop(root_fut);
                    let root = root_res?;
                    phases.leave();
                    if !with_git_list {
                        let (cfg, cfg_elapsed) = config_fut.await?;
                        phases.record(Phase::ConfigBefore, cfg_elapsed);
                        return Ok((root, cfg, None, None));
                    }
                    let worktrees_admin = capture_worktrees_admin(&root.main.common).await;
                    let git_list_fut =
                        ScanPhases::sibling(Some(phases), Phase::GitWorktreeList, git_worktree_list(&root.main.root));
                    if read == CatalogueRead::Refresh {
                        let refresh_fut = refresh_native_worktrees(ctx, w, endpoint, &root.project, deadline, phases);
                        let (_, (cfg, cfg_elapsed), git_list) =
                            tokio::try_join!(Box::pin(refresh_fut), &mut config_fut, Box::pin(git_list_fut))?;
                        phases.record(Phase::ConfigBefore, cfg_elapsed);
                        Ok((root, cfg, Some(git_list), Some(worktrees_admin)))
                    } else {
                        phases.enter(Phase::ConfigBefore);
                        match tokio::try_join!(&mut config_fut, Box::pin(git_list_fut)) {
                            Ok(((cfg, cfg_elapsed), git_list)) => {
                                phases.clear_active();
                                phases.record(Phase::ConfigBefore, cfg_elapsed);
                                Ok((root, cfg, Some(git_list), Some(worktrees_admin)))
                            }
                            Err(err) => {
                                phases.leave();
                                Err(err)
                            }
                        }
                    }
                }
                First::Config(cfg_res) => {
                    let (cfg, cfg_elapsed) = cfg_res?;
                    let root = root_fut.await?;
                    phases.leave();
                    phases.record(Phase::ConfigBefore, cfg_elapsed);
                    if with_git_list && read == CatalogueRead::Refresh {
                        let worktrees_admin = capture_worktrees_admin(&root.main.common).await;
                        let git_list_fut = ScanPhases::sibling(
                            Some(phases),
                            Phase::GitWorktreeList,
                            git_worktree_list(&root.main.root),
                        );
                        let refresh_fut = refresh_native_worktrees(ctx, w, endpoint, &root.project, deadline, phases);
                        let (_, git_list) = tokio::try_join!(Box::pin(refresh_fut), Box::pin(git_list_fut))?;
                        Ok((root, cfg, Some(git_list), Some(worktrees_admin)))
                    } else {
                        Ok((root, cfg, None, None))
                    }
                }
            }
        }
        prechecked => {
            let (pre_local, pre_main) = match prechecked {
                Some(p) => (Some(p.local), p.main),
                None => (None, None),
            };
            let root = root_at_with_prefetched(
                ctx,
                w,
                scoped,
                endpoint,
                remaining_budget(deadline)?,
                pre_local,
                pre_main,
                prefetched,
                Some(&mut *phases),
            )
            .await?;
            phases.leave();
            let config_fut = ScanPhases::sibling(Some(phases), Phase::ConfigBefore, async {
                let started = std::time::Instant::now();
                let cfg =
                    config::EffectiveConfig::load(&root.local.root, &root.local.common, &root.local.admin).await?;
                Ok::<_, Error>((cfg, started.elapsed()))
            });
            if !with_git_list {
                phases.enter(Phase::ConfigBefore);
                let (cfg, cfg_elapsed) = config_fut.await?;
                phases.clear_active();
                phases.record(Phase::ConfigBefore, cfg_elapsed);
                return Ok((root, cfg, None, None));
            }
            let worktrees_admin = capture_worktrees_admin(&root.main.common).await;
            let git_list_fut =
                ScanPhases::sibling(Some(phases), Phase::GitWorktreeList, git_worktree_list(&root.main.root));
            if read == CatalogueRead::Refresh {
                let refresh_fut = refresh_native_worktrees(ctx, w, endpoint, &root.project, deadline, phases);
                let (_, (cfg, cfg_elapsed), git_list) =
                    tokio::try_join!(Box::pin(refresh_fut), Box::pin(config_fut), Box::pin(git_list_fut))?;
                phases.record(Phase::ConfigBefore, cfg_elapsed);
                Ok((root, cfg, Some(git_list), Some(worktrees_admin)))
            } else {
                phases.enter(Phase::ConfigBefore);
                match tokio::try_join!(Box::pin(config_fut), Box::pin(git_list_fut)) {
                    Ok(((cfg, cfg_elapsed), git_list)) => {
                        phases.clear_active();
                        phases.record(Phase::ConfigBefore, cfg_elapsed);
                        Ok((root, cfg, Some(git_list), Some(worktrees_admin)))
                    }
                    Err(err) => {
                        phases.leave();
                        Err(err)
                    }
                }
            }
        }
    }
}

fn resolve_worktree_candidates(
    service_roots: &[String],
    annotations: &str,
    local_root: &Path,
    scope: &Path,
    scoped: bool,
) -> (Vec<(String, PathBuf, String)>, bool, bool, HashSet<PathBuf>) {
    let effective_scope = if scoped { scope } else { Path::new("") };
    let snapshot: HashMap<PathBuf, String> = annotations
        .split("\0\0")
        .filter_map(|s| {
            let entry = s.split('\0').next()?.strip_prefix("worktree ")?;
            Some((physical_git(effective_scope, local_root, entry)?, s.to_owned()))
        })
        .collect();
    let mut seen = HashSet::new();
    let mut registered_roots = HashSet::new();
    let mut resolved = Vec::new();
    let mut root_registered = false;
    let mut missing_snapshot = false;
    for service_root in service_roots {
        let Some(root) = physical_git(effective_scope, local_root, service_root) else { continue };
        registered_roots.insert(root.clone());
        root_registered |= root == local_root;
        if scoped && !root.starts_with(scope) || !seen.insert(root.clone()) {
            continue;
        }
        let Some(meta) = snapshot.get(&root).cloned() else {
            missing_snapshot = true;
            continue;
        };
        resolved.push((service_root.clone(), root, meta));
    }
    (resolved, root_registered, missing_snapshot, registered_roots)
}

#[allow(clippy::too_many_arguments)]
async fn fetch_worktree_candidates(
    ctx: &ScanContext,
    w: &Workspace,
    read: CatalogueRead,
    scoped: bool,
    endpoint: Option<&Arc<crate::opencode_wire::Endpoint>>,
    deadline: tokio::time::Instant,
    project: &str,
    local_root: &Path,
    main_root: &Path,
    prefetched_git_list: Option<(String, Duration)>,
    allow_missing_root: bool,
    phases: &mut ScanPhases,
) -> Result<(u64, Vec<(String, PathBuf, String)>, HashSet<PathBuf>), Error> {
    if read == CatalogueRead::Refresh {
        // Give the SSE bridge task a turn to process any `worktree.updated` emitted by our own
        // `POST /api/worktree/refresh` before we snapshot the post-refresh cache epoch.
        tokio::task::yield_now().await;
    }
    // The reference lists every registration; only the response sizes are bounded.
    let listing = if read != CatalogueRead::Listed {
        phases.enter(Phase::ListLock);
        Some(tokio::time::timeout_at(deadline, ctx.list_gate.clone().lock_owned()).await.map_err(|_| native_error())?)
    } else {
        None
    };
    if read == CatalogueRead::Refresh {
        let observed = cache::advance_refresh_epoch(&ctx.cache, ctx.refresh_flight, ctx.repo_flight.as_ref());
        ctx.observed_epoch.fetch_max(observed, Ordering::Relaxed);
    }
    let remaining = remaining_budget(deadline)?;
    let observation = cache::next_observation();
    phases.enter(Phase::NativeList);
    let native_list_fut = async move {
        let started = std::time::Instant::now();
        let entries = catalogue_native(
            ctx,
            w,
            endpoint,
            Method::GET,
            "/api/worktree",
            &[("projectID", project)],
            None,
            4 << 20,
            remaining,
        )
        .await;
        drop(listing);
        let elapsed = started.elapsed();
        let entries = entries?;
        #[cfg(test)]
        cache::after_native_list().await;
        Ok::<_, Error>((entries, elapsed))
    };
    let ((entries, native_elapsed), (annotations, git_elapsed)) = match prefetched_git_list {
        Some(git_list) => (native_list_fut.await?, git_list),
        None => {
            let git_list_fut = ScanPhases::sibling(Some(phases), Phase::GitWorktreeList, git_worktree_list(main_root));
            tokio::try_join!(Box::pin(native_list_fut), Box::pin(git_list_fut))?
        }
    };
    phases.clear_active();
    phases.record(Phase::NativeList, native_elapsed);
    phases.record(Phase::GitWorktreeList, git_elapsed);
    let entries = entries.as_array().ok_or_else(|| native_error())?;
    phases.entries = entries.len();
    let service_roots: Vec<String> = entries
        .iter()
        .map(|entry| entry["directory"].as_str().map(str::to_owned).ok_or_else(|| native_error()))
        .collect::<Result<Vec<_>, _>>()?;
    phases.enter(Phase::Resolve);
    let scope_for_resolve = ctx.scope.clone();
    let local_root_owned = local_root.to_path_buf();
    let (mut candidates, mut root_registered, missing_snapshot, mut registered_roots, service_roots) =
        inventory_read(move || {
            let (resolved, root_registered, missing, reg) = resolve_worktree_candidates(
                &service_roots,
                &annotations,
                &local_root_owned,
                &scope_for_resolve,
                scoped,
            );
            (resolved, root_registered, missing, reg, service_roots)
        })
        .await
        .map_err(|_| native_error())?;
    if missing_snapshot {
        // If a newly registered worktree appeared in `GET /api/worktree` after the concurrent
        // `git worktree list` started, refresh `git worktree list` once to close the causal gap.
        phases.enter(Phase::GitWorktreeList);
        let retry_annotations =
            crate::git_exec::run_probe(main_root, &["worktree", "list", "--porcelain", "-z"], 4 << 20)
                .await?
                .ok()?
                .text();
        phases.enter(Phase::Resolve);
        let scope_for_resolve = ctx.scope.clone();
        let local_root_owned = local_root.to_path_buf();
        let (retried_candidates, retried_root_registered, _, retried_reg) = inventory_read(move || {
            resolve_worktree_candidates(
                &service_roots,
                &retry_annotations,
                &local_root_owned,
                &scope_for_resolve,
                scoped,
            )
        })
        .await
        .map_err(|_| native_error())?;
        candidates = retried_candidates;
        root_registered = retried_root_registered;
        registered_roots = retried_reg;
    }
    if !allow_missing_root && read == CatalogueRead::Registered && !root_registered {
        let (status, mut body) = silent_native_error();
        body["reason"] = json!(ROOT_REGISTRATION_MISSING);
        return Err((status, body));
    }
    Ok((observation, candidates, registered_roots))
}

pub(super) struct SharedScanData {
    pub(super) project: String,
    pub(super) main: Physical,
    pub(super) config: config::EffectiveConfig,
    pub(super) observation: u64,
    pub(super) verified_roots: Vec<(String, PathBuf, String, Physical)>,
    pub(super) registered_roots: HashSet<PathBuf>,
    pub(super) worktrees_admin: super::tree::WorktreesAdminSnapshot,
}

/// Runs the repository-shared half of a scan (`POST /api/worktree/refresh`, `GET /api/worktree`,
/// `git worktree list`, and sibling verification).
#[allow(clippy::too_many_arguments)]
pub(super) async fn run_shared_repo_scan(
    ctx: &ScanContext,
    w: &Workspace,
    read: CatalogueRead,
    endpoint: &Arc<crate::opencode_wire::Endpoint>,
    project: &str,
    local: &Physical,
    main: &Physical,
    config: &config::EffectiveConfig,
    deadline: tokio::time::Instant,
) -> Result<SharedScanData, Error> {
    let mut phases = ScanPhases::new("repo-shared", read.label(), w.id);
    let result = crate::git_exec::with_timing(phases.git.clone(), async {
        let worktrees_admin = capture_worktrees_admin(&main.common).await;
        let prefetched_git_list = if read == CatalogueRead::Refresh {
            let git_list_fut =
                ScanPhases::sibling(Some(&phases), Phase::GitWorktreeList, git_worktree_list(&main.root));
            let refresh_fut = refresh_native_worktrees(ctx, w, Some(endpoint), project, deadline, &mut phases);
            let (_, git_list) = tokio::try_join!(Box::pin(refresh_fut), Box::pin(git_list_fut))?;
            Some(git_list)
        } else {
            None
        };
        #[cfg(test)]
        if ctx.cache.lock().unwrap().test_fail_after_refresh {
            return Err(native_error());
        }
        let verifier = config.verifier();
        phases.verifier = verifier.label();
        let (observation, candidates, registered_roots) = Box::pin(fetch_worktree_candidates(
            ctx,
            w,
            read,
            false,
            Some(endpoint),
            deadline,
            project,
            &local.root,
            &main.root,
            prefetched_git_list,
            true,
            &mut phases,
        ))
        .await?;
        let verified_roots =
            Box::pin(verify::verify_sibling_checkouts(&ctx.scope, local, main, verifier, candidates, &mut phases))
                .await?;
        phases.trees = verified_roots.len();
        Ok(SharedScanData {
            project: project.to_owned(),
            main: main.clone(),
            config: config.clone(),
            observation,
            verified_roots,
            registered_roots,
            worktrees_admin,
        })
    })
    .await;
    phases.finish(if result.is_ok() {
        "ok"
    } else if phases.timed_out {
        "timeout"
    } else {
        "err"
    });
    result
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn catalogue_in_at_shared(
    ctx: &ScanContext,
    w: &Workspace,
    read: CatalogueRead,
    scoped: bool,
    endpoint: &Arc<crate::opencode_wire::Endpoint>,
    timeout: std::time::Duration,
    prechecked: Option<PrecheckedScan>,
    prefetched: Option<PrefetchedLocation>,
    force_fresh: bool,
    event_fresh_only: bool,
    phases: &mut ScanPhases,
) -> Result<(Arc<Catalogue>, Option<cache::CachedRootProof>, std::time::Instant, Duration, u64), cache::RepoFlightError>
{
    let deadline = tokio::time::Instant::now() + timeout;
    let started = std::time::Instant::now();
    let fail = |err: Error, elapsed: Duration| {
        (
            (err.0, err.1.0, !crate::diagnostics::is_suppressed()),
            Some(Arc::clone(endpoint)),
            ctx.observed_epoch(),
            elapsed,
        )
    };
    let outcome = tokio::time::timeout_at(
        deadline,
        Box::pin(async {
            let (Root { project, local, main }, config, _, _) = Box::pin(resolve_root_and_config(
                ctx,
                w,
                CatalogueRead::Listed,
                scoped,
                Some(endpoint),
                deadline,
                prechecked,
                prefetched,
                false,
                phases,
            ))
            .await
            .map_err(|e| fail(e, started.elapsed()))?;
            let scan = cache::acquire_repo_scan(
                ctx,
                w,
                read,
                endpoint,
                &project,
                &local,
                &main,
                &config,
                deadline,
                force_fresh,
                event_fresh_only,
                phases,
            )
            .await?;
            let native_dir = w.location["directory"].as_str().ok_or_else(|| fail(native_error(), started.elapsed()))?;
            let (cat, root_proof) =
                Box::pin(cache::project_shared_scan(ctx, w, read, scoped, &local, native_dir, &scan, phases))
                    .await
                    .map_err(|e| fail(e, started.elapsed()))?;
            Ok::<_, cache::RepoFlightError>((cat, root_proof, scan.at, scan.scan_duration, scan.observed_epoch))
        }),
    )
    .await;
    match outcome {
        Ok(result) => result,
        Err(_) => {
            phases.timed_out = true;
            Err(fail(native_error(), started.elapsed()))
        }
    }
}

pub(super) async fn catalogue_in_at_timed(
    ctx: &ScanContext,
    w: &Workspace,
    read: CatalogueRead,
    scoped: bool,
    endpoint: Option<&Arc<crate::opencode_wire::Endpoint>>,
    timeout: std::time::Duration,
    prechecked_local: Option<Physical>,
    phases: &mut ScanPhases,
) -> Result<Catalogue, Error> {
    catalogue_in_at_timed_with_prefetch(
        ctx,
        w,
        read,
        scoped,
        endpoint,
        timeout,
        prechecked_local.map(PrecheckedScan::local_only),
        None,
        phases,
    )
    .await
    .map(|(cat, _)| cat)
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn catalogue_in_at_timed_with_prefetch(
    ctx: &ScanContext,
    w: &Workspace,
    read: CatalogueRead,
    scoped: bool,
    endpoint: Option<&Arc<crate::opencode_wire::Endpoint>>,
    timeout: std::time::Duration,
    prechecked: Option<PrecheckedScan>,
    prefetched: Option<PrefetchedLocation>,
    phases: &mut ScanPhases,
) -> Result<(Catalogue, Option<cache::CachedRootProof>), Error> {
    let deadline = tokio::time::Instant::now() + timeout;
    let outcome = tokio::time::timeout_at(
        deadline,
        Box::pin(async {
            let (Root { project, local, main }, config, prefetched_git_list, prefetched_admin) = Box::pin(
                resolve_root_and_config(ctx, w, read, scoped, endpoint, deadline, prechecked, prefetched, true, phases),
            )
            .await?;
            let worktrees_admin = match prefetched_admin {
                Some(snapshot) => snapshot,
                None => capture_worktrees_admin(&main.common).await,
            };
            #[cfg(test)]
            if ctx.cache.lock().unwrap().test_fail_after_refresh {
                return Err(native_error());
            }
            let verifier = config.verifier();
            phases.verifier = verifier.label();
            let native_dir = w.location["directory"].as_str().ok_or_else(|| native_error())?;
            let tail = w.path.strip_prefix(&local.root).map_err(|_| native_error())?;
            let (observation, candidates, _) = Box::pin(fetch_worktree_candidates(
                ctx,
                w,
                read,
                scoped,
                endpoint,
                deadline,
                &project,
                &local.root,
                &main.root,
                prefetched_git_list,
                false,
                phases,
            ))
            .await?;
            let verified_roots =
                Box::pin(verify::verify_sibling_checkouts(&ctx.scope, &local, &main, verifier, candidates, phases))
                    .await?;
            let mut checked =
                Box::pin(verify::project_trees(&ctx.scope, &local, native_dir, tail, verified_roots, phases)).await?;
            phases.trees = checked.len();
            if !ctx.workspace_valid(w.id) {
                return Err(crate::not_found());
            }
            if !checked.iter().any(|t| t.slug == "root" && !t.nested_missing) {
                return Err(native_error());
            }
            Box::pin(verify::verify_catalogue_stable(&local, &main, &checked, &config, phases)).await?;
            checked.sort_by_key(|t| (t.slug != "root", t.branch.clone(), t.slug.clone()));
            let main_root = main.root.clone();
            let root_proof = cache::CachedRootProof::capture(local, main, config);
            Ok((
                Catalogue::new(project, checked, main_root.join(".codenomad/worktrees"), main_root, observation)
                    .with_worktrees_admin(worktrees_admin),
                root_proof,
            ))
        }),
    )
    .await;
    match outcome {
        Ok(result) => result,
        Err(_) => {
            phases.timed_out = true;
            Err(native_error())
        }
    }
}
