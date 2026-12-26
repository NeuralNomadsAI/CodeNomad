//! Project files: listing, previews and writes under an owned checkout,
//! the global file browser and its watches.
pub mod browse;
pub mod content;
mod content_search;
mod list;
mod media;
mod preview;
mod put;
mod resolve;
mod save;
pub mod watch;

pub use list::list;
pub use preview::preview;
#[cfg(test)]
pub use put::Save;
pub use put::put;
pub use resolve::Input;

pub use crate::fs_util::{MAX, host_identity, links, paths, relative, root};
pub(crate) use crate::fs_util::{directory_identity, is_missing_or_not_dir};

use crate::Shared;
use crate::fs_util::{io_error, slash_path, unavailable};
use put::large;
use resolve::{select, version, workspace_path};

pub fn routes() -> axum::Router<Shared> {
    use axum::{extract::DefaultBodyLimit, routing};
    axum::Router::new()
        .route("/api/workspaces/{id}/files", routing::get(list))
        .route("/api/workspaces/{id}/files/preview", routing::get(preview))
        .route("/api/workspaces/{id}/files/media", routing::get(media::workspace))
        .route("/api/workspaces/{id}/files/content-search", routing::get(content_search::route))
        .route(
            "/api/workspaces/{id}/files/content",
            routing::get(content::workspace_content).put(put).layer(DefaultBodyLimit::max(32 * 1024 * 1024)),
        )
        .route("/api/filesystem", routing::get(browse::browse))
        .route("/api/filesystem/folders", routing::post(browse::create_folder))
        .route("/api/filesystem/files/content", routing::get(content::filesystem_content))
        .route("/api/filesystem/files/media", routing::get(media::host))
}

#[cfg(test)]
mod tests;
