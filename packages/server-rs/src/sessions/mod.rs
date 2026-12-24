//! Session-scoped reads beside the relay: pending requests, permission receipts,
//! favorites and history navigation, each checked against the workspace's locations.
pub mod automations;
pub mod cleanup;
pub mod context_usage;
pub mod contracts;
pub mod export;
pub mod favorites;
mod goal;
pub mod history;
mod history_search;
pub(crate) mod long_write;
pub(crate) use history_search::{tool_call as search_tool_call, tool_definition as search_tool_definition};
mod images_conversation;
pub mod import;
pub mod jobs;
pub(crate) mod media;
pub(crate) mod media_stream;
pub mod pending;
pub mod permission_mode;
pub(crate) mod pruned;
pub mod pruning;
pub mod receipts;
pub mod saved_permissions;
pub(crate) mod user_files;

use axum::{
    Extension, Json, Router,
    extract::DefaultBodyLimit,
    http::StatusCode as Status,
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::Shared;

/// The history path's Location readiness (catalogue, then presence challenge), shared with Direct delivery.
pub(crate) async fn prepare_location(
    app: &Shared,
    endpoint: &std::sync::Arc<crate::opencode::Endpoint>,
    directory: &str,
    deadline: tokio::time::Instant,
    still_valid: impl Fn() -> bool,
) {
    let _ = history::prepare(app, endpoint, directory, deadline, still_valid).await;
}

async fn api_not_found() -> Response {
    (Status::NOT_FOUND, Json(json!({ "message": "Not Found" }))).into_response()
}

pub fn routes(shutdown: CancellationToken) -> Router<Shared> {
    Router::new()
        .route("/api/workspaces/{id}/pending-requests", get(pending::snapshot).layer(Extension(shutdown)))
        .route("/api/workspaces/{id}/permission/saved", get(saved_permissions::list))
        .route("/api/workspaces/{id}/session-favorites", get(favorites::list))
        .route("/api/workspaces/{id}/session-favorites/{session}", put(favorites::update))
        .route("/api/workspaces/{id}/session-cleanup/{session}", post(cleanup::route))
        .route(
            "/api/workspaces/{id}/sessions/import",
            post(import::import).layer(DefaultBodyLimit::max(export::MAX_SESSION_EXPORT_BYTES)),
        )
        .route("/api/workspaces/{id}/sessions/{session}/goal", get(goal::read))
        .route("/api/workspaces/{id}/sessions/{session}/context/usage", get(context_usage::read))
        .route("/api/workspaces/{id}/sessions/{session}/export", get(export::export))
        .route("/api/workspaces/{id}/sessions/{session}/jobs", get(jobs::list))
        .route("/api/workspaces/{id}/sessions/{session}/jobs/cancel", post(jobs::cancel))
        .route("/api/workspaces/{id}/sessions/{session}/automations", get(automations::list))
        .route("/api/workspaces/{id}/sessions/{session}/automations/done", delete(automations::delete_done))
        .route("/api/workspaces/{id}/sessions/{session}/automations/{automation}/pause", post(automations::pause))
        .route("/api/workspaces/{id}/sessions/{session}/automations/{automation}/resume", post(automations::resume))
        .route("/api/workspaces/{id}/sessions/{session}/automations/{automation}/run", post(automations::run))
        .route(
            "/api/workspaces/{id}/sessions/{session}/automations/{automation}",
            delete(automations::delete).patch(automations::edit),
        )
        .route("/api/workspaces/{id}/sessions/{session}/permission-receipts", get(receipts::list))
        .route(
            "/api/workspaces/{id}/sessions/{session}/permission-mode",
            get(permission_mode::routes::handle).put(permission_mode::routes::handle),
        )
        .route("/api/workspaces/{id}/session-history/{action}", post(history::handle).fallback(api_not_found))
        .route("/api/workspaces/{id}/session-pruning/preview", post(pruning::preview).fallback(api_not_found))
        .route("/api/workspaces/{id}/session-pruning/prune", post(pruning::prune).fallback(api_not_found))
        .route("/api/workspaces/{id}/session-media/{session}/{message}/{part}/{index}/{sha}", get(media::route))
        .route("/api/workspaces/{id}/session-attachment/{session}/{message}/{index}/{sha}", get(history::attachment))
}
