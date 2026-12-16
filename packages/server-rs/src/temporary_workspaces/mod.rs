//! Temporary workspaces: registered folders under `<config>/temporary-workspaces`
//! persisted in `<config>/temporary-workspaces.json`, with create, abandon, keep and discard.
mod fs_ops;
mod handlers;
mod registry;
mod sessions;
#[cfg(test)]
mod tests;

use axum::{
    Router,
    extract::DefaultBodyLimit,
    routing::{get, post},
};
use serde_json::json;

pub use registry::TemporaryFolderRegistry;

use crate::{App, Shared};

const BODY_LIMIT: usize = 16 * 1024;

#[cfg(test)]
static FAIL_NEXT_REMOVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/workspaces/temporary", get(handlers::list).post(handlers::create))
        .route("/api/workspaces/temporary/abandon", post(handlers::abandon).layer(DefaultBodyLimit::max(BODY_LIMIT)))
        .route("/api/workspaces/{id}/keep", post(handlers::keep))
        .route("/api/workspaces/{id}/discard", post(handlers::discard).layer(DefaultBodyLimit::max(BODY_LIMIT)))
}

fn emit_changed(app: &App, folders: Vec<String>) {
    app.emit(json!({ "type": "workspace.temporaryChanged", "folders": folders }));
}
