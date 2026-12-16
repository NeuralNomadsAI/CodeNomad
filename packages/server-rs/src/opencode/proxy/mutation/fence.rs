//! Permission-rule locking and worktree deletion-fence admission around proxy mutations.
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use axum::http::{Method, StatusCode as Status};
use serde_json::Value;

use super::super::account_validation::VerifiedAccountLocation;
use super::super::guards::foreign;
use super::{ExtraMutationDir, InputRecheck, PromptLocationEntry};
use crate::opencode::upstream_error;
use crate::worktrees::fence as worktree_fence;
use crate::worktrees::ownership::DirectoryAuthority;
use crate::{Error, error};

pub(super) async fn acquire_permission_rules_lock(
    recheck: &InputRecheck<'_>,
    session_patch: bool,
    input: Option<&Value>,
) -> Result<Option<tokio::sync::OwnedMutexGuard<()>>, Error> {
    let lock_permissions =
        session_patch && input.and_then(Value::as_object).is_some_and(|obj| obj.contains_key("permissions"));
    if !lock_permissions {
        return Ok(None);
    }
    #[cfg(test)]
    crate::worktrees::fence_test_trace::record("permission rules", "waiting for PATCH lock");
    let id = recheck.session.ok_or_else(|| upstream_error())?;
    let lock = crate::sessions::permission_mode::lock_patch(id, input.ok_or_else(|| upstream_error())?);
    let lock = tokio::time::timeout_at(recheck.proof_budget.deadline, lock).await.map_err(|_| upstream_error())??;
    let fresh = crate::opencode::session_record_before(recheck.app, recheck.endpoint, id, recheck.proof_budget).await?;
    let prior = recheck.actual.as_ref().ok_or_else(|| upstream_error())?;
    if ["location", "projectID", "parentID", "fork"].iter().any(|key| fresh[*key] != prior[*key])
        || fresh["time"]["created"] != prior["time"]["created"]
    {
        return Err(foreign());
    }
    Ok(Some(lock))
}

pub(super) struct FenceContext<'a, 'r> {
    pub recheck: &'a InputRecheck<'r>,
    pub method: &'a Method,
    pub create: bool,
    #[cfg_attr(not(test), allow(dead_code))]
    pub send_input: bool,
    pub trace_fence: bool,
    pub initial_checkout_root: Option<&'a Path>,
    pub prompt_locations: &'a [PromptLocationEntry],
    pub account_verified_locs: &'a [VerifiedAccountLocation],
    pub extra_mutation_dirs: &'a [ExtraMutationDir],
    pub input_authority: &'a mut Vec<DirectoryAuthority>,
}

struct ProspectiveFallback<'a> {
    raw: &'a str,
    initial: &'a crate::opencode::prompt::Location,
    initial_live: &'a Arc<AtomicBool>,
    observed: tokio::time::Instant,
}

struct LiveRecheck<'a> {
    raw: &'a str,
    initial: &'a crate::opencode::prompt::Location,
    recheck_live: Arc<AtomicBool>,
    authority: Option<DirectoryAuthority>,
}

pub(super) async fn enter_mutation_fence(ctx: FenceContext<'_, '_>) -> Result<Option<worktree_fence::Entered>, Error> {
    #[cfg(test)]
    if ctx.send_input {
        crate::worktrees::fence_test_trace::before_admission().await;
    }
    if matches!(*ctx.method, Method::GET | Method::HEAD) {
        return Ok(None);
    }
    let primary_checkout = resolve_primary_checkout(ctx.recheck, ctx.initial_checkout_root)?;
    let mut checkouts = vec![primary_checkout];
    let (prospective_fallback, live_rechecks) =
        recheck_prompt_locations_before_admit(ctx.recheck, ctx.prompt_locations, &mut checkouts).await?;
    for loc in ctx.account_verified_locs {
        checkouts.push(worktree_fence::identity(&loc.owned.checkout));
    }
    for (_, physical, _, _) in ctx.extra_mutation_dirs {
        checkouts.push(worktree_fence::identity(&worktree_fence::checkout_root(&ctx.recheck.app.scope, physical)));
    }
    checkouts.extend(ctx.recheck.session.map(worktree_fence::session));
    if ctx.trace_fence {
        eprintln!("mutation-fence prompt {:?}: admit", ctx.recheck.session);
    }
    #[cfg(test)]
    if ctx.send_input {
        crate::worktrees::fence_test_trace::after_recheck_before_admit().await;
    }
    let permit = worktree_fence::admit(&checkouts)?;
    verify_prompt_locations_after_admit(ctx.recheck, prospective_fallback, live_rechecks, ctx.input_authority).await?;
    if ctx.create
        && !Box::pin(crate::worktrees::owns(ctx.recheck.app, ctx.recheck.workspace, ctx.recheck.directory)).await
    {
        return Err(foreign());
    }
    Ok(Some(permit))
}

fn resolve_primary_checkout(recheck: &InputRecheck<'_>, initial_checkout_root: Option<&Path>) -> Result<String, Error> {
    if let Some(checkout_root) = initial_checkout_root.filter(|_| recheck.native_directory == Some(recheck.directory)) {
        return Ok(worktree_fence::identity(checkout_root));
    }
    let physical =
        match crate::fs_util::paths::canonical_for(&recheck.app.scope, &recheck.workspace.path, recheck.directory) {
            Some(physical) => physical,
            None => {
                let target = if crate::fs_util::paths::admits_for(
                    &recheck.app.scope,
                    &recheck.workspace.path,
                    recheck.directory,
                ) {
                    crate::worktrees::ownership::resolve_directory(recheck.directory)
                        .unwrap_or_else(|| PathBuf::from(recheck.directory))
                } else {
                    PathBuf::from(recheck.directory)
                };
                if worktree_fence::is_blocked(&worktree_fence::identity(&target)) {
                    return Err(error(Status::CONFLICT, "Worktree deletion is in progress"));
                }
                return Err(foreign());
            }
        };
    Ok(worktree_fence::identity(&worktree_fence::checkout_root(&recheck.app.scope, &physical)))
}

async fn recheck_prompt_locations_before_admit<'a>(
    recheck: &InputRecheck<'_>,
    prompt_locations: &'a [PromptLocationEntry],
    checkouts: &mut Vec<String>,
) -> Result<(Vec<ProspectiveFallback<'a>>, Vec<LiveRecheck<'a>>), Error> {
    // Native reads can outlive a deletion. A prospective directory may
    // still resolve lexically after its original checkout has disappeared.
    let mut prospective_fallback = Vec::new();
    let mut live_rechecks = Vec::new();
    for (raw, initial, (initial_live, observed)) in prompt_locations {
        let key = worktree_fence::identity(&initial.checkout);
        if worktree_fence::is_blocked(&key) {
            return Err(error(Status::CONFLICT, "Worktree deletion is in progress"));
        }
        let recheck_live = worktree_fence::capture_display(&key);
        match recheck
            .prompt_proof(Box::pin(crate::opencode::prompt::directory(recheck.app, recheck.workspace, raw)))
            .await
        {
            Ok(current) if &current == initial => {
                live_rechecks.push(LiveRecheck {
                    raw: raw.as_str(),
                    initial,
                    recheck_live,
                    authority: current.authority,
                });
            }
            _ if worktree_fence::is_blocked(&key) => {
                return Err(error(Status::CONFLICT, "Worktree deletion is in progress"));
            }
            _ if initial_live.load(Ordering::Relaxed) && initial.removed_prospectively(raw, *observed) => {
                prospective_fallback.push(ProspectiveFallback {
                    raw: raw.as_str(),
                    initial,
                    initial_live,
                    observed: *observed,
                });
            }
            Err(error) if error.0.is_server_error() => return Err(error),
            _ => return Err(foreign()),
        }
        checkouts.push(key);
    }
    Ok((prospective_fallback, live_rechecks))
}

async fn verify_prompt_locations_after_admit(
    recheck: &InputRecheck<'_>,
    prospective_fallback: Vec<ProspectiveFallback<'_>>,
    live_rechecks: Vec<LiveRecheck<'_>>,
    input_authority: &mut Vec<DirectoryAuthority>,
) -> Result<(), Error> {
    for entry in prospective_fallback {
        if !entry.initial_live.load(Ordering::Relaxed)
            || !entry.initial.removed_prospectively(entry.raw, entry.observed)
        {
            return Err(foreign());
        }
    }
    for mut entry in live_rechecks {
        if !entry.recheck_live.load(Ordering::Relaxed)
            || entry.authority.is_some_and(|authority| !authority.current(recheck.app))
        {
            match recheck
                .prompt_proof(Box::pin(crate::opencode::prompt::directory(recheck.app, recheck.workspace, entry.raw)))
                .await
            {
                Ok(current) if &current == entry.initial => entry.authority = current.authority,
                Err(error) if error.0.is_server_error() => return Err(error),
                _ => return Err(foreign()),
            }
        }
        input_authority.extend(entry.authority);
    }
    Ok(())
}
