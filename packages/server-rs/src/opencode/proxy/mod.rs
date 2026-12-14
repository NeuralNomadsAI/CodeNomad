//! /workspaces/:id/instance/*: the allowlisted relay to the daemon, confined to the workspace's
//! locations and sessions.
#[cfg(test)]
mod account_tests;
mod account_validation;
pub(crate) mod active_sessions;
mod admission;
#[cfg(test)]
mod background_tests;
mod defer_media;
mod dispatch;
pub(crate) mod guards;
#[cfg(test)]
mod inbox_tests;
mod mutation;
#[cfg(test)]
mod p95_contracts_tests;
mod prepare;
mod project_list;
mod request;
mod session_list;
#[cfg(test)]
mod session_patch_tests;
#[cfg(test)]
mod shell_proxy_tests;
pub(crate) mod shells;
#[cfg(test)]
mod stack_tests;

pub use guards::verify_mutation;
pub(crate) use guards::verify_ordinary_session_at;
pub(crate) use guards::verify_ordinary_session_before;
pub(crate) use session_list::{
    host_git_cache_generation, invalidate_host_git_cache, record_host_git_available_if_current,
};

use axum::{
    extract::{Request, State},
    http::{HeaderValue, Method, header},
    response::{IntoResponse, Response},
};

use crate::{Error, Shared, Workspace};
use guards::{is_account_no_store_route, safe_route};
use prepare::{PreparedRelay, prepare_relay};

pub(in crate::opencode) fn before_dispatch_error((status, body): Error) -> Response {
    (status, [("x-codenomad-before-dispatch", "1")], body).into_response()
}

fn is_account_proxy_path(path: &str, method: &Method) -> bool {
    let Some(suffix) =
        path.strip_prefix("/workspaces/").and_then(|t| t.split_once('/')).and_then(|(_, s)| s.strip_prefix("instance"))
    else {
        return false;
    };
    if let Some(route) = safe_route(suffix) {
        let route = route.trim_end_matches('/');
        if is_account_no_store_route(route, method) {
            return true;
        }
    }
    let trimmed = suffix.trim_end_matches('/');
    trimmed == "/api/credential"
        || trimmed.starts_with("/api/credential/")
        || (trimmed.starts_with("/api/integration/") && trimmed.contains("/connect/"))
}

pub async fn relay(State(app): State<Shared>, request: Request) -> Result<Response, Error> {
    let no_store = is_account_proxy_path(request.uri().path(), request.method());
    let result = Box::pin(relay_inner(app, request)).await;
    if no_store {
        let mut response = match result {
            Ok(response) => response,
            Err(err) => err.into_response(),
        };
        response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        Ok(response)
    } else {
        result
    }
}

fn instruction_entries_suffix(route: &str) -> Option<&str> {
    let (session, suffix) = route.strip_prefix("/api/experimental/session/")?.split_once("/instructions/entries")?;
    (!session.is_empty() && !session.contains('/')).then_some(suffix)
}

pub(crate) fn instruction_collection(route: &str, method: &Method) -> bool {
    *method == Method::GET && instruction_entries_suffix(route) == Some("")
}

pub(crate) fn memory_instruction_mutation(route: &str, method: &Method) -> bool {
    matches!(*method, Method::PUT | Method::DELETE)
        && instruction_entries_suffix(route).and_then(|suffix| suffix.strip_prefix('/'))
            == Some(crate::memory::INSTRUCTION_KEY)
}

pub(crate) fn without_memory_instruction(mut listing: serde_json::Value) -> Option<serde_json::Value> {
    let entries = listing.get_mut("data")?.as_array_mut()?;
    entries.retain(|entry| {
        entry.get("key").and_then(serde_json::Value::as_str).is_some_and(|key| key != crate::memory::INSTRUCTION_KEY)
    });
    Some(serde_json::json!({"data": entries}))
}

async fn relay_inner(app: Shared, request: Request) -> Result<Response, Error> {
    let send_input = is_send_input_request(request.method(), request.uri().path());
    match Box::pin(prepare_relay(app, request, send_input)).await {
        Ok(PreparedRelay::Response(mut response)) => {
            if send_input && !response.status().is_success() {
                response.headers_mut().insert("x-codenomad-before-dispatch", header::HeaderValue::from_static("1"));
            }
            Ok(response)
        }
        Ok(PreparedRelay::Dispatch(ctx)) => Box::pin(dispatch::dispatch_upstream(*ctx)).await,
        Err(err) if send_input => Ok(before_dispatch_error(err)),
        Err(err) => Err(err),
    }
}

fn is_send_input_request(method: &Method, path: &str) -> bool {
    if *method != Method::POST {
        return false;
    }
    let path = path.split(';').next().unwrap_or(path);
    let Some(tail) = path.strip_prefix("/workspaces/") else {
        return false;
    };
    let Some((_, suffix)) = tail.split_once('/') else {
        return false;
    };
    let Some(suffix) = suffix.strip_prefix("instance") else {
        return false;
    };
    let Some(route) = safe_route(suffix) else {
        return false;
    };
    let route = route.strip_suffix('/').unwrap_or(&route);
    route
        .strip_prefix("/api/session/")
        .and_then(|rest| {
            rest.strip_suffix("/prompt")
                .or_else(|| rest.strip_suffix("/command"))
                .or_else(|| rest.strip_suffix("/shell"))
        })
        .is_some_and(|sid| !sid.is_empty() && !sid.contains('/'))
}

async fn wait_workspace_closed(app: &Shared, id: &str, workspace: &Workspace) {
    loop {
        let notified = app.workspace_closed.notified();
        if !app.workspace(id).is_ok_and(|current| current.id == workspace.id && current.path == workspace.path) {
            return;
        }
        notified.await;
    }
}

#[cfg(test)]
mod tests {
    use super::is_send_input_request;
    use super::prepare::allow_global_directory_session_list;
    use axum::http::Method;

    #[test]
    fn remote_memory_instruction_routes_cover_the_collection_and_only_the_memory_key() {
        use super::{instruction_collection, memory_instruction_mutation, without_memory_instruction};
        use serde_json::json;
        let collection = "/api/experimental/session/ses_1/instructions/entries";
        assert!(instruction_collection(collection, &Method::GET));
        for method in [Method::PUT, Method::DELETE] {
            assert!(memory_instruction_mutation(&format!("{collection}/codenomad.memory"), &method));
            assert!(!memory_instruction_mutation(&format!("{collection}/codenomad.voice-mode"), &method));
        }
        let voice = json!({"key": "codenomad.voice-mode", "value": "fixture voice"});
        let memory = json!({"key": "codenomad.memory", "value": "fixture memory"});
        assert_eq!(without_memory_instruction(json!({"data": [voice, memory]})), Some(json!({"data": [voice]})));
        assert!(without_memory_instruction(json!({"unrecognized": [memory]})).is_none());
    }

    #[test]
    fn global_directory_session_list_requires_literal_directory_without_subpath_or_cursor() {
        assert!(allow_global_directory_session_list("global", true, None, false));
        // Rejects `location[directory]`-only queries (`seen_literal_directory == false`) so
        // upstream cannot list cross-workspace global sessions without a `directory` filter.
        assert!(!allow_global_directory_session_list("global", false, None, false));
        assert!(!allow_global_directory_session_list("global", true, Some("sub"), false));
        assert!(!allow_global_directory_session_list("global", true, None, true));
        assert!(!allow_global_directory_session_list("other", true, None, false));
    }

    #[test]
    fn send_input_request_matches_routed_variants_and_rejects_double_slash() {
        assert!(is_send_input_request(&Method::POST, "/workspaces/w/instance/api/session/ses_1/prompt"));
        assert!(is_send_input_request(&Method::POST, "/workspaces/w/instance/api/session/ses_1/prompt/"));
        assert!(is_send_input_request(&Method::POST, "/workspaces/w/instance/api/session/ses_1/prompt;v=1"));
        assert!(is_send_input_request(&Method::POST, "/workspaces/w/instance/api/session/ses_1/%70rompt"));
        assert!(is_send_input_request(&Method::POST, "/workspaces/w/instance/api/session/ses_1/command/"));
        assert!(is_send_input_request(&Method::POST, "/workspaces/w/instance/api/session/ses_1/shell"));
        assert!(is_send_input_request(&Method::POST, "/workspaces/w/instance/api/session/ses_1/shell/"));
        assert!(is_send_input_request(&Method::POST, "/workspaces/w/instance/api/session/ses_1/shell;v=1"));
        assert!(!is_send_input_request(&Method::POST, "/workspaces/w/instance/api/session/ses_1/shell//"));
        assert!(!is_send_input_request(&Method::POST, "/workspaces/w/instance/api/session/a/b/shell"));
        assert!(!is_send_input_request(&Method::GET, "/workspaces/w/instance/api/session/ses_1/shell"));
        assert!(!is_send_input_request(&Method::POST, "/workspaces/w/instance/api/session/ses_1/prompt//"));
        assert!(!is_send_input_request(&Method::POST, "/workspaces/w/instance/api/session/ses_1/command//"));
        assert!(!is_send_input_request(&Method::GET, "/workspaces/w/instance/api/session/ses_1/prompt"));
    }

    #[test]
    fn fence_admit_reports_session_move_distinct_from_worktree_deletion() {
        let session_key = crate::worktrees::fence::session("ses_admit_msg_test");
        let _block = crate::worktrees::fence::try_block(std::slice::from_ref(&session_key)).unwrap();
        let err = crate::worktrees::fence::admit(&["/repo/unused_admit_dir".into(), session_key])
            .err()
            .expect("session move block must refuse admit");
        assert_eq!(err.0, axum::http::StatusCode::CONFLICT);
        assert_eq!(err.1.0, serde_json::json!({ "error": "Session move is in progress" }));
    }
}

pub(crate) fn stream_abort(
    app: crate::Shared,
    workspace_key: String,
    workspace: crate::Workspace,
    endpoint: std::sync::Arc<crate::opencode::Endpoint>,
    cancel: tokio_util::sync::CancellationToken,
) -> crate::shared::AbortFuture {
    Box::pin(async move {
        let workspace_closed = async {
            loop {
                let notified = app.workspace_closed.notified();
                if !app
                    .workspace(&workspace_key)
                    .is_ok_and(|current| current.id == workspace.id && current.path == workspace.path)
                {
                    return;
                }
                notified.await;
            }
        };
        tokio::select! {
            _ = cancel.cancelled() => {}
            _ = app.native.wait_retired(&endpoint) => {}
            _ = workspace_closed => {}
        }
    })
}

/// Stream abort bound to principal revocation, daemon retirement, and an optional total lifetime
/// (without cancelling on workspace close or server shutdown once a proxied request has been
/// dispatched, matching TS `proxy.ts:37-115` and `http-server.ts:261-273`).
pub(crate) fn proxy_stream_abort(
    app: crate::Shared,
    endpoint: std::sync::Arc<crate::opencode::Endpoint>,
    principal: tokio_util::sync::CancellationToken,
    max_duration: Option<std::time::Duration>,
) -> crate::shared::AbortFuture {
    let deadline = max_duration.map(|d| tokio::time::Instant::now() + d);
    Box::pin(async move {
        match deadline {
            Some(at) => tokio::select! {
                biased;
                _ = principal.cancelled() => {}
                _ = app.native.wait_retired(&endpoint) => {}
                _ = tokio::time::sleep_until(at) => {}
            },
            None => tokio::select! {
                biased;
                _ = principal.cancelled() => {}
                _ = app.native.wait_retired(&endpoint) => {}
            },
        }
    })
}
