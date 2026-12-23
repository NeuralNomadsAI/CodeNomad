//! Folders inside a checkout, answered from the filesystem without awaiting Git.
use std::path::PathBuf;

use super::{
    OwnedProof,
    ownership::{self, FastPlacement},
};
use crate::{App, Workspace};

async fn canonical(app: &App, w: &Workspace, directory: &str) -> Option<PathBuf> {
    if !crate::fs_util::paths::admits_for(&app.scope, &w.path, directory) {
        return None;
    }
    let directory = directory.to_owned();
    tokio::task::spawn_blocking(move || {
        crate::bench::checked_fixture_path(std::path::Path::new(&directory))
            .and_then(crate::fs_util::paths::canonicalize)
            .ok()
    })
    .await
    .ok()
    .flatten()
}

/// Whether `directory` is a plain folder inside a checkout of the opened repository.
pub(crate) async fn plain_subfolder(app: &App, w: &Workspace, directory: &str) -> bool {
    let Some(path) = canonical(app, w, directory).await else { return false };
    let (scope, opened) = (app.scope.clone(), w.path.clone());
    tokio::task::spawn_blocking(move || path.starts_with(&scope) && ownership::plain_subfolder(&scope, &opened, &path))
        .await
        .unwrap_or(false)
}

/// `owns_proof` for the actions of one conversation, which a plain subfolder also offers.
pub(crate) async fn conversation_proof(app: &App, w: &Workspace, directory: &str) -> Result<Option<OwnedProof>, ()> {
    if !plain_subfolder(app, w, directory).await {
        return super::owns_proof(app, w, directory).await;
    }
    let directory = directory.to_owned();
    tokio::task::spawn_blocking(move || {
        let path = crate::fs_util::paths::canonicalize(&directory).map_err(|_| ())?;
        let identity = crate::fs_util::directory_identity(&path).map_err(|_| ())?;
        Ok(Some(OwnedProof::Root { directory, path, identity }))
    })
    .await
    .map_err(|_| ())?
}

/// A request location settled before the exact Git proof: `Some(false)` refuses it,
/// `None` leaves it to that proof.
pub(crate) async fn settle_location(
    app: &App,
    w: &Workspace,
    directory: &str,
    read: bool,
    row_write: bool,
) -> Option<bool> {
    if !read {
        return (row_write && plain_subfolder(app, w, directory).await).then_some(true);
    }
    let path = canonical(app, w, directory).await?;
    if path == w.path {
        return Some(true);
    }
    if !path.starts_with(&app.scope) {
        return None;
    }
    // Boxed: the proxy routes run on a 1 MiB stack.
    match Box::pin(ownership::resolve_read_placement(app, w, &path)).await {
        FastPlacement::Owned(_) => Some(true),
        // A refusal proved from the filesystem would only wait for Git to say the same.
        FastPlacement::NotOwned { .. } => Some(false),
        // The catalogue lookup of a read placement, without discovering the folder again.
        FastPlacement::Indeterminate => {
            matches!(Box::pin(super::lookup_owned_tree(app, w, directory)).await, Ok(Some(_))).then_some(true)
        }
    }
}
