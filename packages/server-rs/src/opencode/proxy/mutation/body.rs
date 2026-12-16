//! Request body reading, JSON parsing, field allowlists, and account/location validation.
use axum::{
    body::Body,
    http::{Method, StatusCode as Status},
    response::Response,
};
use serde_json::{Value, json};

use super::super::account_validation::{
    VerifiedAccountLocation, capture_account_location, resolve_account_locations, validate_account_body,
    validate_workspace_location_body,
};
use super::super::guards::{
    carrier_denied, is_account_no_store_route, is_json_content_type, is_mcp_toggle, one_location, schedule_input,
};
use super::{InputRecheck, MutationRoute};
use crate::opencode::{controls, upstream_error};
use crate::worktrees::ownership::DirectoryAuthority;
use crate::{Error, error, not_found, unavailable};

#[derive(Default)]
pub(super) struct ParsedBody {
    pub root_permissions: Option<Value>,
    pub input: Option<Value>,
    pub input_authority: Vec<DirectoryAuthority>,
    pub account_verified_locs: Vec<VerifiedAccountLocation>,
    pub account_query_resolved: Option<String>,
    pub account_body_resolved: Option<String>,
    pub account_context_dir: Option<String>,
    pub has_body_location: bool,
}

pub(super) enum BodyOutcome {
    Ready(ParsedBody),
    Early(Response),
}

pub(super) struct BodyContext<'a, 'r> {
    pub recheck: &'a InputRecheck<'r>,
    pub head: &'a axum::http::request::Parts,
    pub route: &'a str,
    pub flags: MutationRoute,
    pub control: Option<controls::Control<'a>>,
    pub send_input: bool,
    pub shell: bool,
    pub body_limit: usize,
    pub declared: Option<usize>,
    pub pending_body: &'a mut Option<Body>,
    pub prompt_input: &'a mut Option<Value>,
    pub requested_dirs: &'a [String],
    pub location_context_dir: Option<&'a str>,
    pub target: &'a reqwest::Url,
}

pub(super) async fn parse_and_validate_body(ctx: BodyContext<'_, '_>) -> Result<BodyOutcome, Error> {
    if ctx.control.is_some() || matches!(ctx.head.method, Method::POST | Method::PUT | Method::PATCH | Method::DELETE) {
        let (data, body_empty) = read_json_body(
            ctx.recheck,
            ctx.head,
            ctx.control.is_some(),
            ctx.flags.scoped_mutation,
            ctx.body_limit,
            ctx.declared,
            ctx.pending_body,
            ctx.prompt_input,
        )
        .await?;
        if let Some(control) = ctx.control {
            let input = validate_control_body(control, &ctx.head.method, ctx.target, data)?;
            return Ok(BodyOutcome::Ready(ParsedBody { input, ..ParsedBody::default() }));
        }
        if ctx.flags.scoped_mutation {
            let parsed = Box::pin(validate_scoped_mutation_body(
                ctx.recheck,
                ctx.route,
                &ctx.head.method,
                ctx.flags.account_mutation,
                ctx.requested_dirs,
                ctx.location_context_dir,
                data,
                body_empty,
            ))
            .await?;
            return Ok(BodyOutcome::Ready(parsed));
        }
        return Box::pin(validate_session_mutation_body(
            ctx.recheck,
            ctx.route,
            &ctx.head.method,
            ctx.flags,
            ctx.send_input,
            ctx.shell,
            data,
            body_empty,
        ))
        .await;
    }
    if is_account_no_store_route(ctx.route, &ctx.head.method) {
        let parsed =
            Box::pin(resolve_no_store_account_locations(ctx.recheck, ctx.requested_dirs, ctx.location_context_dir))
                .await?;
        return Ok(BodyOutcome::Ready(parsed));
    }
    Ok(BodyOutcome::Ready(ParsedBody::default()))
}

#[allow(clippy::too_many_arguments)]
async fn read_json_body(
    recheck: &InputRecheck<'_>,
    head: &axum::http::request::Parts,
    has_control: bool,
    scoped_mutation: bool,
    body_limit: usize,
    declared: Option<usize>,
    pending_body: &mut Option<Body>,
    prompt_input: &mut Option<Value>,
) -> Result<(Value, bool), Error> {
    if let Some(data) = prompt_input.take() {
        return Ok((data, false));
    }
    let contents = tokio::select! {
        biased;
        _ = recheck.principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
        _ = recheck.app.native.wait_retired(recheck.endpoint) => return Err(upstream_error()),
        _ = recheck.app.wait_workspace_closed(recheck.workspace) => return Err(not_found()),
        res = crate::opencode::proxy_body::read(
            pending_body.take().ok_or_else(|| upstream_error())?,
            body_limit,
            declared,
        ) => res?,
    };
    if contents.is_empty() {
        return Ok((json!({}), true));
    }
    if !is_json_content_type(&head.headers) {
        return Err(if has_control {
            controls::invalid("Invalid session control")
        } else if scoped_mutation {
            error(Status::BAD_REQUEST, "Invalid request body")
        } else {
            error(Status::BAD_REQUEST, "Session request requires a JSON object")
        });
    }
    let data = serde_json::from_slice(&contents).map_err(|_| error(Status::BAD_REQUEST, "Invalid JSON"))?;
    Ok((data, false))
}

fn validate_control_body(
    control: controls::Control<'_>,
    method: &Method,
    target: &reqwest::Url,
    data: Value,
) -> Result<Option<Value>, Error> {
    if data.as_object().is_some_and(schedule_input) {
        return Err(carrier_denied());
    }
    control.validate(&data, target)?;
    Ok((*method != Method::DELETE).then_some(data))
}

#[allow(clippy::too_many_arguments)]
async fn validate_scoped_mutation_body(
    recheck: &InputRecheck<'_>,
    route: &str,
    method: &Method,
    account_mutation: bool,
    requested_dirs: &[String],
    location_context_dir: Option<&str>,
    data: Value,
    body_empty: bool,
) -> Result<ParsedBody, Error> {
    let Value::Object(mut data) = data else {
        return Err(error(Status::BAD_REQUEST, "Invalid request body"));
    };
    if schedule_input(&data) {
        return Err(carrier_denied());
    }
    let is_credential = account_mutation && route.starts_with("/api/credential/");
    let opened = recheck.workspace.location["directory"].as_str().ok_or_else(|| upstream_error())?;
    let resolved =
        resolve_account_locations(recheck.app, recheck.workspace, &data, opened, requested_dirs, location_context_dir)
            .await?;
    if account_mutation {
        validate_account_body(route, method, &data, body_empty)?;
    } else {
        validate_workspace_location_body(route, method, &data, body_empty)?;
    }
    let mut parsed = ParsedBody::default();
    if !is_credential {
        parsed.account_query_resolved = resolved.queries.first().map(|loc| loc.owned.directory.clone());
        parsed.account_body_resolved = resolved.body.as_ref().map(|loc| loc.owned.directory.clone());
        if let Some(ctx_loc) = &resolved.context {
            parsed.account_context_dir = Some(ctx_loc.owned.directory.clone());
        }
        parsed.has_body_location = resolved.body.is_some();
    }
    // Native OpenCode account, MCP toggle, and plugin package endpoints take
    // `location[directory]` or `x-opencode-directory` rather than a body `location`
    // (including `location: null`); global credential mutations consume it only for
    // workspace authority and deletion fencing.
    data.remove("location");
    parsed.account_verified_locs.extend(resolved.queries);
    for item in [resolved.context, resolved.body].into_iter().flatten() {
        parsed.account_verified_locs.push(item);
    }
    if parsed.account_verified_locs.is_empty() && !is_credential {
        parsed
            .account_verified_locs
            .push(capture_account_location(recheck.app, recheck.workspace, opened.to_owned()).await?);
    }
    let omit_empty_body =
        body_empty || (is_credential && *method == Method::POST) || (is_mcp_toggle(route, method) && data.is_empty());
    if *method != Method::DELETE && !omit_empty_body {
        parsed.input = Some(Value::Object(data));
    }
    Ok(parsed)
}

fn allowed_session_fields(route: &str, method: &Method, flags: MutationRoute) -> &'static [&'static str] {
    if flags.create {
        &["title", "location", "agent", "model"]
    } else if flags.fork {
        &["before"]
    } else if flags.revert_stage {
        &["messageID", "partID"]
    } else if flags.compact {
        &["id", "delivery"]
    } else if flags.background || flags.wait || *method == Method::DELETE {
        &[]
    } else if flags.session_patch {
        &["permissions", "title", "archived"]
    } else if flags.inbox_patch {
        &["delivery"]
    } else if route.ends_with("/agent") {
        &["agent"]
    } else if route.ends_with("/model") {
        &["model"]
    } else if route.ends_with("/generate") {
        &["prompt"]
    } else if route.contains("/instructions/entries/") {
        &["value"]
    } else {
        &["text", "delivery", "id"]
    }
}

fn validate_session_field_values(flags: MutationRoute, data: &serde_json::Map<String, Value>) -> Result<(), Error> {
    if flags.session_patch {
        if data.is_empty() {
            return Err(error(Status::BAD_REQUEST, "Session patch requires at least one field"));
        }
        if let Some(title) = data.get("title")
            && !title.as_str().is_some_and(|s| !s.trim().is_empty() && s.len() <= 4096)
        {
            return Err(error(Status::BAD_REQUEST, "Invalid session title"));
        }
        if let Some(archived) = data.get("archived")
            && !archived.is_boolean()
        {
            return Err(error(Status::BAD_REQUEST, "Invalid session archived flag"));
        }
    }
    if flags.compact {
        if let Some(id) = data.get("id")
            && !id.as_str().is_some_and(|s| !s.trim().is_empty())
        {
            return Err(error(Status::BAD_REQUEST, "Invalid compact id"));
        }
        if let Some(delivery) = data.get("delivery")
            && !matches!(delivery.as_str(), Some("steer" | "queue"))
        {
            return Err(error(Status::BAD_REQUEST, "Invalid compact delivery"));
        }
    }
    if flags.inbox_patch
        && let Some(delivery) = data.get("delivery")
        && !matches!(delivery.as_str(), Some("steer" | "queue"))
    {
        return Err(error(Status::BAD_REQUEST, "Invalid inbox delivery"));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn validate_session_mutation_body(
    recheck: &InputRecheck<'_>,
    route: &str,
    method: &Method,
    flags: MutationRoute,
    send_input: bool,
    shell: bool,
    data: Value,
    body_empty: bool,
) -> Result<BodyOutcome, Error> {
    let Value::Object(mut data) = data else {
        return Err(error(
            Status::BAD_REQUEST,
            if send_input { "Session input requires a JSON object" } else { "Session request requires a JSON object" },
        ));
    };
    if !send_input && data.contains_key("parentID") {
        return Err(error(Status::FORBIDDEN, "Parent session creation is not available through a workspace"));
    }
    if !send_input && let Some(location) = data.get("location") {
        one_location(location, recheck.directory)?;
    }
    if schedule_input(&data) {
        return Err(carrier_denied());
    }
    let fields = allowed_session_fields(route, method, flags);
    if !send_input && data.keys().any(|key| !fields.contains(&key.as_str())) {
        return Ok(BodyOutcome::Early(unavailable()));
    }
    validate_session_field_values(flags, &data)?;
    let mut parsed = ParsedBody::default();
    if send_input && !shell {
        parsed.input_authority.extend(
            recheck
                .prompt_proof(Box::pin(crate::opencode::prompt::validate(recheck.app, recheck.workspace, &data)))
                .await?,
        );
    }
    if flags.create {
        if !Box::pin(crate::worktrees::exact_root_supported(recheck.app, recheck.workspace)).await? {
            return Ok(BodyOutcome::Early(unavailable()));
        }
        data.insert("location".into(), json!({"directory": recheck.directory}));
        parsed.root_permissions =
            crate::sessions::permission_mode::new_root(recheck.app, recheck.endpoint, recheck.directory, true).await?;
        if let Some(block) = &parsed.root_permissions {
            data.insert("permissions".into(), block.clone());
        }
    }
    if *method != Method::DELETE && !((flags.background || flags.wait || flags.inbox_patch) && body_empty) {
        parsed.input = Some(Value::Object(data));
    }
    Ok(BodyOutcome::Ready(parsed))
}

async fn resolve_no_store_account_locations(
    recheck: &InputRecheck<'_>,
    requested_dirs: &[String],
    location_context_dir: Option<&str>,
) -> Result<ParsedBody, Error> {
    let opened = recheck.workspace.location["directory"].as_str().ok_or_else(|| upstream_error())?;
    let empty = serde_json::Map::new();
    let resolved =
        resolve_account_locations(recheck.app, recheck.workspace, &empty, opened, requested_dirs, location_context_dir)
            .await?;
    let mut parsed = ParsedBody::default();
    if let Some(q_loc) = resolved.queries.first() {
        parsed.account_query_resolved = Some(q_loc.owned.directory.clone());
    }
    if let Some(ctx_loc) = &resolved.context {
        parsed.account_context_dir = Some(ctx_loc.owned.directory.clone());
    }
    parsed.account_verified_locs.extend(resolved.queries);
    if let Some(ctx_loc) = resolved.context {
        parsed.account_verified_locs.push(ctx_loc);
    }
    if parsed.account_verified_locs.is_empty() {
        parsed
            .account_verified_locs
            .push(capture_account_location(recheck.app, recheck.workspace, opened.to_owned()).await?);
    }
    Ok(parsed)
}
