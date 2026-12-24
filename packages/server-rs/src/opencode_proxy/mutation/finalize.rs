//! Target query rewriting, control receipt preparation, and post-fence session verification.
use std::sync::Arc;

use axum::http::StatusCode as Status;
use serde_json::Value;

use super::super::guards::{
    carrier_denied, directory_identity, foreign, is_carrier_session, same_directory, same_target,
};
use super::{ExtraMutationDir, InputRecheck, MutationRoute};
use crate::opencode::{controls, upstream_error};
use crate::{Error, not_found};

pub(super) struct QueryRewrite<'a> {
    pub route: &'a str,
    pub flags: MutationRoute,
    pub explicit: bool,
    pub session: Option<&'a str>,
    pub session_list: bool,
    pub directory: &'a str,
    pub account_query_resolved: Option<&'a str>,
    pub account_body_resolved: Option<&'a str>,
    pub account_context_dir: Option<&'a str>,
    pub has_body_location: bool,
}

pub(super) fn rewrite_target_query(target: &mut reqwest::Url, args: QueryRewrite<'_>) {
    rewrite_existing_query_locations(target, args.route, args.flags.account_mutation, args.account_query_resolved);
    append_default_query_location(target, &args);
}

fn rewrite_existing_query_locations(
    target: &mut reqwest::Url,
    route: &str,
    account_mutation: bool,
    account_query_resolved: Option<&str>,
) {
    if account_mutation && route.starts_with("/api/credential/") {
        let pairs: Vec<(String, String)> = target
            .query_pairs()
            .into_owned()
            .filter(|(k, _)| !matches!(k.as_str(), "directory" | "location[directory]"))
            .collect();
        if pairs.is_empty() {
            target.set_query(None);
        } else {
            target.query_pairs_mut().clear().extend_pairs(pairs);
        }
    } else if let Some(translated) = account_query_resolved {
        let mut emitted_location = false;
        let mut pairs: Vec<(String, String)> = Vec::new();
        for (k, v) in target.query_pairs().into_owned() {
            if matches!(k.as_str(), "directory" | "location[directory]") {
                if !emitted_location {
                    emitted_location = true;
                    pairs.push(("location[directory]".into(), translated.to_owned()));
                }
            } else {
                pairs.push((k, v));
            }
        }
        target.query_pairs_mut().clear().extend_pairs(pairs);
    }
}

fn append_default_query_location(target: &mut reqwest::Url, args: &QueryRewrite<'_>) {
    if args.flags.scoped_mutation
        && !args.route.starts_with("/api/credential/")
        && !args.explicit
        && args.account_context_dir.is_none()
        && let Some(translated) = args.account_body_resolved
    {
        target.query_pairs_mut().append_pair("location[directory]", translated);
    } else if !args.explicit
        && !args.has_body_location
        && args.account_context_dir.is_none()
        && !args.flags.create
        && args.session.is_none()
        && !matches!(args.route, "/api/project" | "/api/session/active")
        && !args.route.starts_with("/api/credential/")
    {
        target
            .query_pairs_mut()
            .append_pair(if args.session_list { "directory" } else { "location[directory]" }, args.directory);
    }
}

pub(super) async fn prepare_control_receipt(
    recheck: &InputRecheck<'_>,
    head: &axum::http::request::Parts,
    control: Option<controls::Control<'_>>,
    input: Option<&Value>,
) -> Result<Option<crate::sessions::receipts::Prepared>, Error> {
    let (Some(control), Some(session_id)) = (control, recheck.session) else {
        return Ok(None);
    };
    let (review, compact_rejection) = if matches!(control, controls::Control::Permission(_)) {
        let mut review_headers = head.headers.get_all("x-codenomad-permission-review").into_iter();
        let review_version = match (review_headers.next(), review_headers.next()) {
            (None, _) => None,
            (Some(value), None) => match value.to_str() {
                Ok("v1") => Some("v1"),
                Ok(controls::REVIEW_V2_HEADER) => Some(controls::REVIEW_V2_HEADER),
                _ => return Err(controls::invalid("Invalid permission review version")),
            },
            (Some(_), Some(_)) => return Err(controls::invalid("Invalid permission review version")),
        };
        let mut diff_headers = head.headers.get_all("x-codenomad-permission-diff").into_iter();
        let expected_header = match (diff_headers.next(), diff_headers.next()) {
            (None, _) => None,
            (Some(value), None) => {
                Some(value.to_str().map_err(|_| controls::invalid("Invalid permission diff identity"))?)
            }
            (Some(_), Some(_)) => return Err(controls::invalid("Invalid permission diff identity")),
        };
        let decision = input.and_then(|value| value["decision"].as_str());
        let review = if decision == Some("reject") {
            controls::ReviewCheck::Reject
        } else {
            match review_version {
                Some(controls::REVIEW_V2_HEADER) => {
                    let Some(proof) = expected_header else {
                        return Err(controls::invalid("Missing reviewed permission identity"));
                    };
                    if !controls::is_valid_review_proof_v2(proof) {
                        return Err(controls::invalid("Invalid permission review identity"));
                    }
                    controls::ReviewCheck::V2 { proof, require_save: decision == Some("always") }
                }
                Some("v1") => {
                    let Some(expected) = expected_header else {
                        return Err(controls::invalid("Missing reviewed permission diff identity"));
                    };
                    controls::ReviewCheck::V1(expected)
                }
                _ => controls::ReviewCheck::Legacy(expected_header),
            }
        };
        let compact_rejection = matches!(review_version, Some("v1" | "v2")) && decision == Some("reject");
        (review, compact_rejection)
    } else {
        (controls::ReviewCheck::Reject, false)
    };
    let Some(request) = control
        .pending(recheck.app, recheck.endpoint, session_id, review, compact_rejection, recheck.proof_budget)
        .await?
    else {
        return Ok(None);
    };
    let prepared = crate::sessions::receipts::prepare(
        recheck.app,
        recheck.endpoint,
        &request,
        input.ok_or_else(|| upstream_error())?,
        recheck.proof_budget,
    )
    .await?;
    Ok(Some(prepared))
}

pub(super) async fn verify_non_input_mutation_under_fence(
    recheck: &InputRecheck<'_>,
    session: &str,
    extra_mutation_dirs: &[ExtraMutationDir],
    deletion: bool,
) -> Result<(), Error> {
    let verify_under_fence =
        Box::pin(verify_session_and_dirs_under_fence(recheck, session, extra_mutation_dirs, deletion));
    tokio::select! {
        biased;
        _ = recheck.principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
        _ = recheck.app.native.wait_retired(recheck.endpoint) => return Err(upstream_error()),
        _ = recheck.app.wait_workspace_closed(recheck.workspace) => return Err(not_found()),
        res = tokio::time::timeout_at(recheck.proof_budget.deadline, verify_under_fence) => {
            res.map_err(|_| upstream_error())??;
        },
    }
    recheck.principal.live()?;
    if !recheck.app.workspace_current(recheck.workspace) {
        return Err(foreign());
    }
    if !recheck.app.native.endpoint().is_some_and(|current| Arc::ptr_eq(&current, recheck.endpoint)) {
        return Err(upstream_error());
    }
    Ok(())
}

async fn verify_session_and_dirs_under_fence(
    recheck: &InputRecheck<'_>,
    session: &str,
    extra_mutation_dirs: &[ExtraMutationDir],
    deletion: bool,
) -> Result<(), Error> {
    let fresh = crate::opencode::session_record_before(recheck.app, recheck.endpoint, session, recheck.proof_budget)
        .await
        .map_err(|e| if e.0 == Status::NOT_FOUND { foreign() } else { e })?;
    if recheck.actual.as_ref().is_none_or(|record| !same_target(record, &fresh)) {
        return Err(foreign());
    }
    if is_carrier_session(session, &fresh) {
        return Err(carrier_denied());
    }
    let fresh_dir = fresh["location"]["directory"].as_str().ok_or_else(foreign)?;
    if recheck
        .bound_directory
        .is_some_and(|bound| !same_directory(&recheck.app.scope, &recheck.workspace.path, fresh_dir, bound))
    {
        return Err(foreign());
    }
    verify_target_and_extra_checkouts(recheck, fresh_dir, extra_mutation_dirs, deletion).await?;
    // Final synchronous physical-identity and liveness checks after all `.await`s
    // so no alias or checkout can retarget while probing another location.
    verify_physical_liveness_sync(recheck, extra_mutation_dirs)
}

async fn verify_target_and_extra_checkouts(
    recheck: &InputRecheck<'_>,
    fresh_dir: &str,
    extra_mutation_dirs: &[ExtraMutationDir],
    deletion: bool,
) -> Result<(), Error> {
    if let (Some((_, physical, _)), Some(admitted)) = (recheck.initial_identity, recheck.input_checkout) {
        if !Box::pin(crate::worktrees::ownership::capture_directory_with_refresh(
            recheck.app,
            recheck.workspace,
            physical,
            false,
        ))
        .await?
        .is_some_and(|current| admitted.same_checkout(&current))
        {
            return Err(foreign());
        }
    } else if !Box::pin(crate::worktrees::owns_location(recheck.app, recheck.workspace, fresh_dir, deletion)).await {
        return Err(foreign());
    }
    for (_raw, physical, _initial_id, proof) in extra_mutation_dirs {
        if !Box::pin(crate::worktrees::ownership::capture_directory_with_refresh(
            recheck.app,
            recheck.workspace,
            physical,
            false,
        ))
        .await?
        .is_some_and(|current| proof.same_checkout(&current))
        {
            return Err(foreign());
        }
    }
    Ok(())
}

fn verify_physical_liveness_sync(
    recheck: &InputRecheck<'_>,
    extra_mutation_dirs: &[ExtraMutationDir],
) -> Result<(), Error> {
    if recheck.initial_identity.is_some() && recheck.input_checkout.is_some() && !recheck.location_live() {
        return Err(foreign());
    }
    for (raw, physical, initial_id, proof) in extra_mutation_dirs {
        let current_id = directory_identity(&recheck.app.scope, &recheck.workspace.path, Some(raw.as_str()), false);
        if !current_id.as_ref().is_some_and(|(r, p, id)| r == physical && p == physical && id == initial_id)
            || !proof.live(physical)
        {
            return Err(foreign());
        }
    }
    Ok(())
}
