//! Request intake, route classification, endpoint acquisition, and upstream request construction.
use std::{
    collections::BTreeMap,
    sync::{Arc, OnceLock, atomic::AtomicBool},
    time::Duration,
};

use axum::{
    Json,
    body::Body,
    extract::Request,
    http::{Method, StatusCode as Status, header, request::Parts},
    response::Response,
};
use serde_json::{Value, json};
use tokio::time::Instant;

use super::guards::{
    ALLOWED, carrier_denied, changes_only_the_row, foreign, guarded, is_account_no_store_route,
    is_background_shell_route, is_hop_by_hop_connection_token, is_instruction_entry, is_session_row,
    is_workspace_location_mutation, parse_location_context, safe_route_with_segments, schedule_input,
    valid_mcp_route_segment, valid_segment,
};
use super::{active_sessions, shells};
use crate::opencode::{
    Endpoint, PROXY_IDLE, admission as native_admission, controls, pre_dispatch_unavailable, prompt,
    proof_read::ProofReadBudget, proxy_body, upstream_error,
};
use crate::{Error, Shared, Workspace, error, not_found, unavailable};

pub(super) type PromptLocation = (String, prompt::Location, (Arc<AtomicBool>, Instant));

pub(super) struct ParsedRequest {
    pub head: Parts,
    pub principal: crate::auth_types::Principal,
    pub id: String,
    pub workspace: Workspace,
    pub endpoint: Arc<Endpoint>,
    pub route: String,
    pub route_segments: Vec<String>,
    pub opened: String,
    pub command: bool,
    pub shell: bool,
    pub send_input: bool,
    pub body_limit: usize,
    pub declared: Option<usize>,
    pub pending_body: Option<Body>,
    pub prompt_input: Option<Value>,
    pub prompt_raw_body: Option<Vec<u8>>,
    pub prompt_locations: Vec<PromptLocation>,
    pub prompt_query: Option<String>,
    pub session: Option<String>,
    pub is_global_session_path: bool,
    pub message_list: bool,
    pub permission_summary: bool,
    pub account_route: bool,
    pub resolved_location_route: bool,
    pub active_deadline: Option<active_sessions::ActiveDeadline>,
    pub list_deadline: Instant,
    pub defer_media: bool,
    pub parsed_location_context: Option<Value>,
    pub global_form: bool,
    pub global_form_directory: Option<String>,
    pub requested_dirs: Vec<String>,
    pub requested: Option<String>,
    pub target: reqwest::Url,
    pub trace_fence: bool,
    pub inbox_or_background: bool,
    pub instruction_entry: bool,
    pub allow_subfolder: bool,
    /// A write of the conversation's row alone: see `changes_only_the_row`.
    pub row_only: bool,
}

pub(super) enum IntakeOutcome {
    Ready(Box<ParsedRequest>, ProofReadBudget),
    Early(Response),
}

pub(super) fn invalid_path() -> Error {
    error(Status::BAD_REQUEST, "Invalid workspace instance path")
}

pub(super) fn session_action(route: &str) -> Option<&str> {
    route.strip_prefix("/api/session/")?.split_once('/').map(|(_, action)| action)
}

pub(super) async fn parse_and_acquire(
    app: &Shared,
    request: Request,
    send_input_hint: bool,
) -> Result<IntakeOutcome, Error> {
    let (head, body) = request.into_parts();
    let principal =
        head.extensions.get::<crate::auth_types::Principal>().cloned().ok_or_else(crate::auth_types::unauthorized)?;
    let (id, suffix) = {
        let raw_path = if send_input_hint {
            head.uri.path().split(';').next().unwrap_or(head.uri.path())
        } else {
            head.uri.path()
        };
        let tail = raw_path.strip_prefix("/workspaces/").ok_or_else(invalid_path)?;
        let (id, suffix) = tail.split_once('/').ok_or_else(invalid_path)?;
        let suffix = suffix.strip_prefix("instance").ok_or_else(invalid_path)?;
        (id.to_owned(), suffix.to_owned())
    };
    let workspace = app.workspace(&id)?;
    let (mut route, route_segments) = safe_route_with_segments(&suffix).ok_or_else(invalid_path)?;
    if route.ends_with('/') {
        route.pop();
    }
    if (route.starts_with("/api/credential/") || route.starts_with("/api/integration/"))
        && route.trim_start_matches('/').split('/').any(|seg| !valid_segment(seg))
    {
        return Err(invalid_path());
    }
    if route.starts_with("/api/experimental/mcp/") {
        let segs: Vec<&str> = route.trim_start_matches('/').split('/').collect();
        let valid_mcp = if segs.len() == 5 && matches!(segs[4], "connect" | "disconnect") {
            valid_mcp_route_segment(segs[3])
        } else {
            segs.iter().all(|seg| valid_segment(seg))
        };
        if !valid_mcp {
            return Err(invalid_path());
        }
    }
    let prompt = head.method == Method::POST && route.starts_with("/api/session/") && route.ends_with("/prompt");
    let command = head.method == Method::POST && route.starts_with("/api/session/") && route.ends_with("/command");
    let shell = head.method == Method::POST && route.starts_with("/api/session/") && route.ends_with("/shell");
    let send_input = prompt || command || shell;
    let body_limit = if prompt { prompt::BODY_LIMIT } else { 1024 * 1024 };
    let control = controls::classify(&route, &head.method);
    if !ALLOWED.iter().any(|(m, pat)| *m == head.method.as_str() && pat.is_match(&route)) {
        return Err(error(Status::FORBIDDEN, "OpenCode route is not available through a workspace"));
    }
    if super::memory_instruction_mutation(&route, &head.method)
        && head.extensions.get::<crate::auth_types::MemoryOptInRequired>().is_some()
        && !crate::settings::remote_servers::multi_backend_explicitly_enabled(&app.settings)
    {
        return Ok(IntakeOutcome::Early(unavailable()));
    }
    if control.is_none() && !guarded(&route, &head.method) {
        return Ok(IntakeOutcome::Early(unavailable()));
    }
    let declared =
        head.headers.get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<usize>().ok());
    if (control.is_some() || matches!(head.method, Method::POST | Method::PUT | Method::PATCH | Method::DELETE))
        && declared.is_some_and(|length| length > body_limit)
    {
        tokio::select! {
            biased;
            _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
            _ = app.wait_workspace_closed(&workspace) => return Err(not_found()),
            _ = proxy_body::read(body, body_limit, declared) => {}
        }
        principal.live()?;
        if !app.workspace(&id).is_ok_and(|current| current.id == workspace.id && current.path == workspace.path) {
            return Err(not_found());
        }
        return Err(proxy_body::too_large());
    }
    let mut pending_body = Some(body);
    // The fields of a row `PATCH` decide its proof. The bytes go back for the usual validation.
    let mut row_patch = Default::default();
    if head.method == Method::PATCH && is_session_row(&route) {
        row_patch = tokio::select! {
            biased;
            _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
            _ = app.wait_workspace_closed(&workspace) => return Err(not_found()),
            res = proxy_body::read(pending_body.take().ok_or_else(|| upstream_error())?, body_limit, declared) => {
                res?
            }
        };
        pending_body = Some(Body::from(row_patch.clone()));
    }
    let mut prompt_directories = Vec::new();
    let mut prompt_raw_bytes = None;
    let mut prompt_input = if send_input {
        let bytes = tokio::select! {
            biased;
            _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
            _ = app.wait_workspace_closed(&workspace) => return Err(not_found()),
            res = proxy_body::read(pending_body.take().ok_or_else(|| upstream_error())?, body_limit, declared) => {
                res?
            }
        };
        let data = prompt::parse(&head.headers, &bytes)?;
        if data.as_object().is_some_and(schedule_input) {
            return Err(carrier_denied());
        }
        // The reference rejects inline-data budgets before Location/path ownership.
        if !shell {
            prompt::budget(&data)?;
        }
        prompt_directories =
            prompt::locations(&data, workspace.location["directory"].as_str().ok_or_else(|| upstream_error())?)?;
        if !bytes.is_empty() {
            prompt_raw_bytes = Some(bytes);
        }
        Some(data)
    } else {
        None
    };
    let opened = workspace.location["directory"].as_str().ok_or_else(|| upstream_error())?.to_owned();
    let session_path = route.strip_prefix("/api/session/").or_else(|| route.strip_prefix("/api/experimental/session/"));
    let is_global_session_path = session_path.is_some_and(|path| path.split('/').next() == Some("global"));
    let session = session_path
        .and_then(|path| path.split('/').next())
        .filter(|v| !matches!(*v, "active" | "global"))
        .map(str::to_owned);
    let action = session_action(&route);
    let message_list = head.method == Method::GET && action == Some("message");
    let permission_summary = head.method == Method::GET
        && action == Some("permission")
        && head.headers.get("x-codenomad-permission-diff").is_some_and(|value| value == "summary-v1");
    let account_route = is_account_no_store_route(&route, &head.method);
    let resolved_location_route = account_route || is_workspace_location_mutation(&route, &head.method);
    let active_deadline = (route == "/api/session/active").then(|| active_sessions::start_deadline(workspace.id));
    let list_deadline = Instant::now() + PROXY_IDLE;
    let proof_budget = ProofReadBudget::new();
    let global_form = controls::is_global_form(&route, &head.method);
    let deadline = if let Some(active) = active_deadline {
        active.filter
    } else if global_form || (session.is_some() && !message_list) {
        proof_budget.deadline
    } else if message_list {
        list_deadline.min(Instant::now() + Duration::from_secs(30))
    } else {
        Instant::now() + Duration::from_secs(30)
    };
    let endpoint = tokio::select! {
        biased;
        _ = principal.0.cancelled() => {
            return if send_input {
                Ok(IntakeOutcome::Early(crate::auth_types::unauthorized_before_dispatch()))
            } else {
                Err(crate::auth_types::unauthorized())
            };
        }
        _ = app.wait_workspace_closed(&workspace) => return Err(not_found()),
        acquired = app.native.acquire(deadline) => match acquired {
            Ok(endpoint) => endpoint,
            Err(ref refusal @ native_admission::Refusal::Unsupported { ref actual, reason }) => {
                let body = if account_route {
                    json!({
                        "error": "opencode_update_required",
                        "message": "OpenCode update required",
                        "minimumVersion": native_admission::MINIMUM_VERSION,
                        "reason": reason,
                    })
                } else {
                    json!({
                        "error": "opencode_update_required",
                        "message": refusal.to_string(),
                        "actualVersion": actual,
                        "minimumVersion": native_admission::MINIMUM_VERSION,
                        "reason": reason,
                    })
                };
                return Err((Status::UPGRADE_REQUIRED, Json(body)));
            }
            Err(_) => return Err(if send_input { pre_dispatch_unavailable() } else { upstream_error() }),
        },
    };
    // Ensure bundled plugins are prepared for this captured connection before dispatching
    // (TS `opencode-service.ts:148-166`). Fast-paths when `STATE.prepared` already matches.
    tokio::select! {
        biased;
        _ = principal.0.cancelled() => {
            return if send_input {
                Ok(IntakeOutcome::Early(crate::auth_types::unauthorized_before_dispatch()))
            } else {
                Err(crate::auth_types::unauthorized())
            };
        }
        _ = app.native.wait_retired(&endpoint) => {
            return Err(if send_input { pre_dispatch_unavailable() } else { upstream_error() });
        }
        _ = app.wait_workspace_closed(&workspace) => return Err(not_found()),
        _ = tokio::time::timeout_at(deadline, app.prepare_extensions(&endpoint)) => {}
    }
    let opened_check = opened.clone();
    let expected_workspace = workspace.path.clone();
    let opened_ok = tokio::select! {
        biased;
        _ = principal.0.cancelled() => {
            return if send_input {
                Ok(IntakeOutcome::Early(crate::auth_types::unauthorized_before_dispatch()))
            } else {
                Err(crate::auth_types::unauthorized())
            };
        }
        _ = app.native.wait_retired(&endpoint) => {
            return Err(if send_input { pre_dispatch_unavailable() } else { upstream_error() });
        }
        _ = app.wait_workspace_closed(&workspace) => return Err(not_found()),
        res = tokio::time::timeout_at(
            deadline,
            tokio::task::spawn_blocking(move || {
                crate::fs_util::paths::canonicalize(&opened_check).ok().as_ref() == Some(&expected_workspace)
            }),
        ) => {
            res.map_err(|_| if send_input { pre_dispatch_unavailable() } else { upstream_error() })?
                .map_err(|_| if send_input { pre_dispatch_unavailable() } else { upstream_error() })?
        }
    };
    if !opened_ok {
        return Err(foreign());
    }
    let mut translated_directories = BTreeMap::new();
    let mut prompt_locations = Vec::new();
    for directory in prompt_directories {
        let (translated, live, observed) =
            tokio::time::timeout_at(deadline, Box::pin(prompt::observe_directory(app, &workspace, &directory)))
                .await
                .map_err(|_| pre_dispatch_unavailable())??;
        translated_directories.insert(directory.clone(), translated.directory.clone());
        prompt_locations.push((directory, translated, (live, observed)));
    }
    let prompt_raw_body = if translated_directories.is_empty() {
        prompt_raw_bytes
    } else {
        if let Some(data) = &mut prompt_input {
            prompt::translate(data, &translated_directories);
        }
        None
    };
    let mut target = endpoint.url.clone();
    target.set_query(head.uri.query());
    let defer_media = message_list && crate::sessions::media::wants_deferred(&head.headers);
    // Validate `x-codenomad-location` shape and query selectors before any session lookup
    // (TS `http-server.ts:1133-1136, 1248-1269` & `proxy-locations.ts:27-34`).
    let parsed_location_context = parse_location_context(&head.headers)?;
    let global_form_directory = if global_form {
        let invalid_form = || error(Status::BAD_REQUEST, "Invalid Form location");
        if head.headers.contains_key("x-opencode-workspace") {
            return Err(invalid_form());
        }
        let mut values = head.headers.get_all("x-opencode-directory").iter();
        let header_dir = if let Some(value) = values.next() {
            if values.next().is_some() {
                return Err(invalid_form());
            }
            let raw = value.to_str().ok().ok_or_else(invalid_form)?;
            let decoded = crate::shared::decode_component(raw).ok_or_else(invalid_form)?;
            if decoded.trim().is_empty() || decoded.contains('\0') {
                return Err(invalid_form());
            }
            Some(decoded)
        } else {
            None
        };
        if let Some(ctx) = &parsed_location_context {
            let expected = header_dir.as_deref().unwrap_or(opened.as_str());
            if ctx["directory"].as_str() != Some(expected) {
                return Err(error(Status::BAD_REQUEST, "Conflicting Form location"));
            }
        }
        if let Some(dir) = &header_dir
            && !tokio::time::timeout_at(proof_budget.deadline, Box::pin(crate::worktrees::owns(app, &workspace, dir)))
                .await
                .map_err(|_| upstream_error())?
        {
            return Err(foreign());
        }
        header_dir
    } else {
        None
    };
    let (mut dir_count, mut loc_dir_count) = (0usize, 0usize);
    let mut invalid_query = false;
    let mut requested_dirs: Vec<String> = Vec::new();
    for (k, v) in target.query_pairs() {
        match k.as_ref() {
            "directory" => {
                dir_count += 1;
                if v.trim().is_empty() || v.contains('\0') {
                    invalid_query = true;
                } else {
                    requested_dirs.push(v.into_owned());
                }
            }
            "location[directory]" => {
                loc_dir_count += 1;
                if v.trim().is_empty() || v.contains('\0') {
                    invalid_query = true;
                } else {
                    requested_dirs.push(v.into_owned());
                }
            }
            "workspace" | "workspaceID" | "location[workspace]" | "location[workspaceID]" => {
                invalid_query = true;
            }
            _ => {}
        }
    }
    if dir_count > 1 || loc_dir_count > 1 || invalid_query {
        return Err(error(Status::BAD_REQUEST, "Location does not belong to workspace"));
    }
    let requested = requested_dirs.first().cloned();
    if is_background_shell_route(&route, &head.method) {
        return Ok(IntakeOutcome::Early(
            shells::handle(
                app,
                &workspace,
                &endpoint,
                &principal,
                &head,
                &route,
                &opened,
                &requested_dirs,
                parsed_location_context.as_ref(),
            )
            .await?,
        ));
    }
    let prompt_query = if send_input && let Some(raw) = &requested {
        if let Some(translated) = translated_directories.get(raw) {
            Some(translated.clone())
        } else {
            let (location, live, observed) =
                tokio::time::timeout_at(deadline, Box::pin(prompt::observe_directory(app, &workspace, raw)))
                    .await
                    .map_err(|_| pre_dispatch_unavailable())??;
            let translated = location.directory.clone();
            prompt_locations.push((raw.clone(), location, (live, observed)));
            Some(translated)
        }
    } else {
        None
    };
    static TRACE_FENCE: OnceLock<bool> = OnceLock::new();
    let trace_fence =
        send_input && *TRACE_FENCE.get_or_init(|| std::env::var_os("CNRS_MUTATION_FENCE_TRACE").is_some());
    let inbox_or_background = session.is_some()
        && ((head.method == Method::GET && route.ends_with("/inbox"))
            || (matches!(head.method, Method::PATCH | Method::DELETE)
                && route
                    .strip_prefix("/api/session/")
                    .and_then(|r| r.split_once("/inbox/"))
                    .is_some_and(|(sid, item)| !sid.is_empty() && !item.is_empty() && !item.contains('/')))
            || (head.method == Method::POST && route.ends_with("/background")));
    let session_control = session.is_some()
        && (control.is_some()
            || (head.method == Method::GET
                && action.is_some_and(|a| matches!(a, "permission" | "form") || a.starts_with("permission/")))
            || (head.method == Method::POST && matches!(action, Some("agent" | "model" | "generate"))));
    let instruction_entry = is_instruction_entry(&route, &head.method);
    let compact_or_wait = session.is_some()
        && head.method == Method::POST
        && ((route.starts_with("/api/session/") && route.ends_with("/compact"))
            || (route.starts_with("/api/experimental/session/") && route.ends_with("/wait")));
    let allow_subfolder =
        send_input || message_list || inbox_or_background || compact_or_wait || session_control || instruction_entry;
    let row_only = session.is_some() && is_session_row(&route) && changes_only_the_row(&head.method, &row_patch);
    let parsed = ParsedRequest {
        head,
        principal,
        id,
        workspace,
        endpoint,
        route,
        route_segments,
        opened,
        command,
        shell,
        send_input,
        body_limit,
        declared,
        pending_body,
        prompt_input,
        prompt_raw_body,
        prompt_locations,
        prompt_query,
        session,
        is_global_session_path,
        message_list,
        permission_summary,
        account_route,
        resolved_location_route,
        active_deadline,
        list_deadline,
        defer_media,
        parsed_location_context,
        global_form,
        global_form_directory,
        requested_dirs,
        requested,
        target,
        trace_fence,
        inbox_or_background,
        instruction_entry,
        allow_subfolder,
        row_only,
    };
    Ok(IntakeOutcome::Ready(Box::new(parsed), proof_budget))
}

pub(super) fn build_upstream_request(
    app: &Shared,
    endpoint: &Endpoint,
    head: Parts,
    target: reqwest::Url,
    directory_header: Option<&str>,
    input: Option<&Value>,
    raw_json_body: Option<Vec<u8>>,
    project_instructions: bool,
) -> (String, reqwest::RequestBuilder) {
    let method_str = head.method.to_string();
    let mut upstream =
        app.native.client_for(endpoint).request(head.method, target).basic_auth("opencode", Some(&endpoint.password));
    // Forward all sanitized request headers across every proxied route (including Accept,
    // conditionals, Range, If-Range), matching TS `sanitizeInstanceProxyRequestHeaders`
    // (`http-server.ts:1836-1858`). `content-type` is omitted here and set below
    // whenever a JSON body is forwarded.
    for (name, value) in &head.headers {
        let lower = name.as_str();
        // The opt-in can change in flight; request a complete, decodable list for projection.
        if project_instructions && matches!(lower, "range" | "if-none-match" | "if-modified-since" | "accept-encoding")
        {
            continue;
        }
        let blocked = matches!(
            lower,
            "authorization"
                | "connection"
                | "cookie"
                | "forwarded"
                | "host"
                | "keep-alive"
                | "proxy-authenticate"
                | "proxy-authorization"
                | "proxy-connection"
                | "set-cookie"
                | "te"
                | "trailer"
                | "transfer-encoding"
                | "upgrade"
                | "content-length"
                | "content-type"
                | "x-forwarded-for"
                | "x-forwarded-host"
                | "x-forwarded-port"
                | "x-forwarded-proto"
                | "x-codenomad-location"
                | "x-codenomad-human-answer"
                | "x-codenomad-media"
                | "x-codenomad-pending-reconciliation"
                | "x-codenomad-permission-diff"
                | "x-codenomad-permission-review"
                | "x-codenomad-session-directory"
                | "x-codenomad-session-placement"
        ) || lower.starts_with("x-opencode-")
            || is_hop_by_hop_connection_token(&head.headers, lower);
        if !blocked {
            upstream = upstream.header(name, value);
        }
    }
    if let Some(dir) = directory_header {
        let encoded = percent_encoding::utf8_percent_encode(dir, percent_encoding::NON_ALPHANUMERIC).to_string();
        upstream = upstream.header("x-opencode-directory", encoded);
    }
    if let Some(raw) = raw_json_body.filter(|_| input.is_some()) {
        upstream = upstream.header(header::CONTENT_TYPE, "application/json").body(raw);
    } else if let Some(input) = input {
        upstream = upstream.json(input);
    }
    (method_str, upstream)
}
