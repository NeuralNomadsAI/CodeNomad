//! Pre-send profile environment application, memory sync, provider selection, and permission refresh.
use std::{collections::BTreeMap, path::Path, time::Duration};

use axum::{
    http::{Method, StatusCode as Status},
    response::Response,
};
use serde_json::Value;

use super::super::guards::foreign;
use super::{InputRecheck, PromptLocationEntry};
use crate::Error;
use crate::opencode::{
    Endpoint,
    session_environment::{PendingSnapshot, Snapshot, start_snapshot, unavailable as env_unavailable},
};
use crate::worktrees::ownership::DirectoryAuthority;

pub(super) enum PreSendOutcome {
    Ready { permission_refreshed: bool },
    Early(Response),
}

pub(super) struct PreSendContext<'a, 'r> {
    pub recheck: &'a InputRecheck<'r>,
    pub command: bool,
    pub shell: bool,
    pub input: Option<&'a Value>,
    pub input_authority: &'a mut Vec<DirectoryAuthority>,
    pub prompt_locations: &'a [PromptLocationEntry],
    pub pending_env: &'a mut Option<PendingSnapshot>,
}

pub(super) async fn prepare_send_input(ctx: PreSendContext<'_, '_>) -> Result<PreSendOutcome, Error> {
    let session = ctx.recheck.session.ok_or_else(|| crate::opencode::pre_dispatch_unavailable())?;
    let url = environment_url(ctx.recheck.endpoint, session)?;
    let env_snapshot = resolve_env_snapshot(ctx.recheck, ctx.pending_env).await?;
    if ctx.command
        && let Some(Value::Object(input)) = ctx.input
    {
        ctx.input_authority.extend(
            ctx.recheck
                .prompt_proof(crate::opencode::prompt::validate(ctx.recheck.app, ctx.recheck.workspace, input))
                .await?,
        );
    }
    let pre_env_fresh = match verify_or_early_unauthorized(ctx.recheck).await? {
        Ok((fresh, _)) => fresh,
        Err(response) => return Ok(PreSendOutcome::Early(response)),
    };
    verify_prompt_locations_and_authority(ctx.recheck, ctx.prompt_locations, ctx.input_authority)?;
    put_session_environment(ctx.recheck, url, &env_snapshot.variables).await?;
    if !ctx.shell
        && let Some(response) = sync_memory_and_provider_selection(ctx.recheck, &env_snapshot, session).await?
    {
        return Ok(PreSendOutcome::Early(response));
    }
    refresh_permissions_if_needed(ctx.recheck, &pre_env_fresh).await
}

fn environment_url(endpoint: &Endpoint, session: &str) -> Result<reqwest::Url, Error> {
    let mut url = endpoint.url.clone();
    url.path_segments_mut().map_err(|_| crate::opencode::pre_dispatch_unavailable())?.clear().extend([
        "api",
        "session",
        session,
        "environment",
    ]);
    Ok(url)
}

async fn resolve_env_snapshot(
    recheck: &InputRecheck<'_>,
    pending_env: &mut Option<PendingSnapshot>,
) -> Result<Snapshot, Error> {
    match pending_env.take() {
        Some(pending) => recheck.prompt_proof(pending.finish()).await,
        None => recheck.prompt_proof(start_snapshot(recheck.app.settings.location.config.clone()).finish()).await,
    }
    .inspect_err(|_| eprintln!("Session input refused before dispatch: profile environment snapshot unavailable"))
}

async fn verify_or_early_unauthorized(
    recheck: &InputRecheck<'_>,
) -> Result<Result<(Value, crate::worktrees::ownership::DirectoryProof), Response>, Error> {
    match recheck.verify().await {
        Ok(proof) => Ok(Ok(proof)),
        Err(e) if e.0 == Status::UNAUTHORIZED => Ok(Err(crate::auth_types::unauthorized_before_dispatch())),
        Err(e) => Err(e),
    }
}

fn verify_prompt_locations_and_authority(
    recheck: &InputRecheck<'_>,
    prompt_locations: &[PromptLocationEntry],
    input_authority: &[DirectoryAuthority],
) -> Result<(), Error> {
    let verified_physical = recheck.initial_identity.as_ref().map(|(_, physical, _)| physical.as_path());
    if prompt_locations.iter().any(|(raw, p, _)| {
        if recheck.native_directory == Some(raw.as_str())
            && verified_physical == Some(Path::new(&p.directory))
            && !crate::bench::isolated_opencode()
        {
            return false;
        }
        crate::worktrees::ownership::resolve_directory(raw).as_deref() != Some(Path::new(&p.directory))
    }) {
        return Err(foreign());
    }
    if input_authority.iter().any(|authority| !authority.current(recheck.app)) {
        return Err(crate::opencode::pre_dispatch_unavailable());
    }
    Ok(())
}

async fn put_session_environment(
    recheck: &InputRecheck<'_>,
    url: reqwest::Url,
    variables: &BTreeMap<String, String>,
) -> Result<(), Error> {
    let remaining = recheck.proof_budget.deadline.saturating_duration_since(tokio::time::Instant::now());
    if remaining.is_zero() {
        return Err(crate::opencode::pre_dispatch_unavailable());
    }
    #[derive(serde::Serialize)]
    struct EnvironmentPayload<'a> {
        variables: &'a BTreeMap<String, String>,
    }
    let response = recheck
        .app
        .native
        .client
        .request(Method::PUT, url)
        .basic_auth("opencode", Some(&recheck.endpoint.password))
        .json(&EnvironmentPayload { variables })
        .timeout(Duration::from_secs(15).min(remaining))
        .send()
        .await
        .map_err(|error| {
            eprintln!(
                "Session input refused before dispatch: OpenCode environment PUT failed (timeout={})",
                error.is_timeout()
            );
            env_unavailable()
        })?;
    if !response.status().is_success() {
        eprintln!(
            "Session input refused before dispatch: OpenCode environment PUT HTTP {}",
            response.status().as_u16()
        );
        return Err(env_unavailable());
    }
    Ok(())
}

async fn sync_memory_and_provider_selection(
    recheck: &InputRecheck<'_>,
    env_snapshot: &Snapshot,
    session: &str,
) -> Result<Option<Response>, Error> {
    // `syncSessionMemoryContext`: advisory, bounded to its own 2 s budget.
    let _ = tokio::time::timeout_at(
        recheck.proof_budget.deadline,
        crate::memory::sync_with_enabled(
            recheck.app,
            recheck.endpoint,
            session,
            env_snapshot.memory_enabled,
            || async { recheck.verify().await.is_ok() },
        ),
    )
    .await;
    if !env_snapshot.provider_auto_select {
        return Ok(None);
    }
    let directory = recheck.directory;
    match recheck
        .prompt_proof(crate::provider_usage::selection::before_send(
            recheck.app,
            recheck.endpoint,
            recheck.principal,
            session,
            |dir| async move { dir == directory && recheck.verify().await.is_ok() },
        ))
        .await
    {
        Ok(()) => Ok(None),
        Err(e) if e.0 == Status::UNAUTHORIZED => Ok(Some(crate::auth_types::unauthorized_before_dispatch())),
        Err(e) => {
            eprintln!("Session input refused before dispatch: account selection HTTP {}", e.0.as_u16());
            Err(e)
        }
    }
}

async fn refresh_permissions_if_needed(
    recheck: &InputRecheck<'_>,
    pre_env_fresh: &Value,
) -> Result<PreSendOutcome, Error> {
    if !recheck.actual.as_ref().is_none_or(crate::sessions::permission_mode::needs_refresh)
        && !crate::sessions::permission_mode::needs_refresh(pre_env_fresh)
    {
        return Ok(PreSendOutcome::Ready { permission_refreshed: false });
    }
    let (fresh, permission_proof) = match verify_or_early_unauthorized(recheck).await? {
        Ok(proof) => proof,
        Err(response) => return Ok(PreSendOutcome::Early(response)),
    };
    #[cfg(test)]
    crate::worktrees::fence_test_trace::record("permission rules", "waiting for send refresh");
    match crate::sessions::permission_mode::refresh_before_send_with_budget(
        recheck.app,
        recheck.endpoint,
        &fresh,
        recheck.proof_budget,
        || {
            recheck.principal.live().is_ok()
                && recheck.app.native.current(recheck.endpoint)
                && recheck.location_live()
                && permission_proof.current(recheck.app)
        },
    )
    .await
    {
        Ok(()) => {}
        Err(_) if recheck.principal.0.is_cancelled() => {
            return Ok(PreSendOutcome::Early(crate::auth_types::unauthorized_before_dispatch()));
        }
        Err(e) => {
            eprintln!("Session input refused before dispatch: permission refresh HTTP {}", e.0.as_u16());
            return Err(if e.0 == Status::BAD_GATEWAY { crate::opencode::pre_dispatch_unavailable() } else { e });
        }
    }
    #[cfg(test)]
    crate::worktrees::fence_test_trace::record("permission rules", "send refresh finished");
    Ok(PreSendOutcome::Ready { permission_refreshed: true })
}
