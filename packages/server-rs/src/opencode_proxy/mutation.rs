//! Request body validation, permission-rule locking, worktree mutation fences, and pre-send sync.
mod body;
mod fence;
mod finalize;
mod pre_send;
mod recheck;

use std::{
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
};

use axum::{body::Body, http::Method, response::Response};
use serde_json::Value;

pub(super) use super::account_validation::{VerifiedAccountLocation, verify_account_location_live};
use super::guards::{foreign, is_account_mutation, is_session_deletion, is_workspace_location_mutation};
use crate::opencode::{controls, upstream_error};
use crate::worktrees::ownership::DirectoryAuthority;
use crate::{Error, not_found};
pub(super) use recheck::InputRecheck;

type PromptLocationEntry = (String, crate::opencode::prompt::Location, (Arc<AtomicBool>, tokio::time::Instant));
type ExtraMutationDir = (String, PathBuf, String, crate::worktrees::ownership::DirectoryProof);

pub(super) struct PreparedMutation {
    pub fork: bool,
    pub root_permissions: Option<Value>,
    pub input: Option<Value>,
    pub input_authority: Vec<DirectoryAuthority>,
    pub rules_lock: Option<tokio::sync::OwnedMutexGuard<()>>,
    pub mutation: Option<crate::worktrees::fence::Entered>,
    pub account_manual: Option<crate::provider_usage::selection::ManualGuard>,
    pub account_context_dir: Option<String>,
    pub account_verified_locs: Vec<VerifiedAccountLocation>,
    pub receipt: Option<crate::sessions::receipts::Prepared>,
    pub permission_refreshed: bool,
}

pub(super) enum MutationOutcome {
    Ready(PreparedMutation),
    Early(Response),
}

pub(super) struct MutationContext<'a> {
    pub recheck: &'a InputRecheck<'a>,
    pub head: &'a axum::http::request::Parts,
    pub route: &'a str,
    pub control: Option<controls::Control<'a>>,
    pub send_input: bool,
    pub command: bool,
    pub shell: bool,
    pub body_limit: usize,
    pub declared: Option<usize>,
    pub pending_body: &'a mut Option<Body>,
    pub prompt_input: &'a mut Option<Value>,
    pub prompt_locations:
        &'a [(String, crate::opencode::prompt::Location, (Arc<std::sync::atomic::AtomicBool>, tokio::time::Instant))],
    pub extra_mutation_dirs: &'a [(String, PathBuf, String, crate::worktrees::ownership::DirectoryProof)],
    pub pending_env: &'a mut Option<crate::opencode::session_environment::PendingSnapshot>,
    pub trace_fence: bool,
    pub explicit: bool,
    pub requested_dirs: &'a [String],
    pub location_context_dir: Option<&'a str>,
    pub session_list: bool,
    pub target: &'a mut reqwest::Url,
    pub initial_checkout_root: Option<&'a Path>,
}

#[derive(Clone, Copy)]
struct MutationRoute {
    create: bool,
    fork: bool,
    revert_stage: bool,
    background: bool,
    compact: bool,
    wait: bool,
    account_mutation: bool,
    scoped_mutation: bool,
    inbox_patch: bool,
    session_patch: bool,
}

impl MutationRoute {
    fn classify(route: &str, method: &Method, session: Option<&str>) -> Self {
        let account_mutation = is_account_mutation(route, method);
        let scoped_mutation = account_mutation || is_workspace_location_mutation(route, method);
        Self {
            create: route == "/api/session" && *method == Method::POST,
            fork: session.is_some() && route.ends_with("/fork") && *method == Method::POST,
            revert_stage: session.is_some() && route.ends_with("/revert/stage") && *method == Method::POST,
            background: route.starts_with("/api/session/") && route.ends_with("/background") && *method == Method::POST,
            compact: session.is_some()
                && route.starts_with("/api/session/")
                && route.ends_with("/compact")
                && *method == Method::POST,
            wait: session.is_some()
                && route.starts_with("/api/experimental/session/")
                && route.ends_with("/wait")
                && *method == Method::POST,
            account_mutation,
            scoped_mutation,
            inbox_patch: session.is_some()
                && *method == Method::PATCH
                && route.strip_prefix("/api/session/").and_then(|r| r.split_once("/inbox/")).is_some_and(
                    |(sid, item)| !sid.is_empty() && !sid.contains('/') && !item.is_empty() && !item.contains('/'),
                ),
            session_patch: session.is_some()
                && *method == Method::PATCH
                && route.strip_prefix("/api/session/").is_some_and(|r| !r.contains('/')),
        }
    }
}

pub(super) async fn prepare_mutation(ctx: MutationContext<'_>) -> Result<MutationOutcome, Error> {
    let MutationContext {
        recheck,
        head,
        route,
        control,
        send_input,
        command,
        shell,
        body_limit,
        declared,
        pending_body,
        prompt_input,
        prompt_locations,
        extra_mutation_dirs,
        pending_env,
        trace_fence,
        explicit,
        requested_dirs,
        location_context_dir,
        session_list,
        target,
        initial_checkout_root,
    } = ctx;
    let flags = MutationRoute::classify(route, &head.method, recheck.session);
    let body::ParsedBody {
        root_permissions,
        input,
        mut input_authority,
        account_verified_locs,
        account_query_resolved,
        account_body_resolved,
        account_context_dir,
        has_body_location,
    } = match Box::pin(body::parse_and_validate_body(body::BodyContext {
        recheck,
        head,
        route,
        flags,
        control,
        send_input,
        shell,
        body_limit,
        declared,
        pending_body,
        prompt_input,
        requested_dirs,
        location_context_dir,
        target: &*target,
    }))
    .await?
    {
        body::BodyOutcome::Ready(parsed) => parsed,
        body::BodyOutcome::Early(response) => return Ok(MutationOutcome::Early(response)),
    };
    let rules_lock =
        Box::pin(fence::acquire_permission_rules_lock(recheck, flags.session_patch, input.as_ref())).await?;
    // A turn should find the tools of this server. Before the fences, which a wait must not hold, and for at most a
    // quarter of what is left of the send's own time.
    if send_input && !shell && recheck.session.is_some() {
        let now = tokio::time::Instant::now();
        let left = recheck.proof_budget.deadline.saturating_duration_since(now);
        let until = now + crate::bundled_plugins::readiness::WAIT.min(left / 4);
        crate::tool_link::before_send(recheck.app, recheck.directory, until).await;
    }
    let mutation = Box::pin(fence::enter_mutation_fence(fence::FenceContext {
        recheck,
        method: &head.method,
        create: flags.create,
        send_input,
        trace_fence,
        initial_checkout_root,
        prompt_locations,
        account_verified_locs: &account_verified_locs,
        extra_mutation_dirs,
        input_authority: &mut input_authority,
    }))
    .await?;
    let account_manual = if flags.account_mutation {
        Some(recheck.app.provider_usage.accounts.manual_fence(recheck.endpoint).await)
    } else {
        None
    };
    for loc in &account_verified_locs {
        if !verify_account_location_live(recheck.app, recheck.workspace, loc).await {
            return Err(foreign());
        }
    }
    let permission_refreshed = if send_input {
        match Box::pin(pre_send::prepare_send_input(pre_send::PreSendContext {
            recheck,
            command,
            shell,
            input: input.as_ref(),
            input_authority: &mut input_authority,
            prompt_locations,
            pending_env,
        }))
        .await?
        {
            pre_send::PreSendOutcome::Ready { permission_refreshed } => permission_refreshed,
            pre_send::PreSendOutcome::Early(response) => return Ok(MutationOutcome::Early(response)),
        }
    } else {
        false
    };
    finalize::rewrite_target_query(
        target,
        finalize::QueryRewrite {
            route,
            flags,
            explicit,
            session: recheck.session,
            session_list,
            directory: recheck.directory,
            account_query_resolved: account_query_resolved.as_deref(),
            account_body_resolved: account_body_resolved.as_deref(),
            account_context_dir: account_context_dir.as_deref(),
            has_body_location,
        },
    );
    if !recheck.app.inner.lock().unwrap().workspaces.iter().any(|w| w.id == recheck.workspace.id) {
        return Err(not_found());
    }
    if !recheck.app.native.current(recheck.endpoint) {
        return Err(if send_input { crate::opencode::pre_dispatch_unavailable() } else { upstream_error() });
    }
    let receipt = Box::pin(finalize::prepare_control_receipt(recheck, head, control, input.as_ref())).await?;
    if mutation.is_some()
        && !send_input
        && let Some(session) = recheck.session
    {
        let deletion = is_session_deletion(recheck.session, route, &head.method);
        Box::pin(finalize::verify_non_input_mutation_under_fence(recheck, session, extra_mutation_dirs, deletion))
            .await?;
    }
    Ok(MutationOutcome::Ready(PreparedMutation {
        fork: flags.fork,
        root_permissions,
        input,
        input_authority,
        rules_lock,
        mutation,
        account_manual,
        account_context_dir,
        account_verified_locs,
        receipt,
        permission_refreshed,
    }))
}
