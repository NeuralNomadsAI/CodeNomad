//! Folders inside a checkout, answered from the filesystem without awaiting Git.
use std::path::{Path, PathBuf};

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

/// The canonical path of a plain folder inside a checkout of the opened repository, with what
/// `read` saw of it before the check: a folder swapped in afterwards does not match it.
async fn checked_subfolder<T: Send + 'static>(
    app: &App,
    w: &Workspace,
    directory: &str,
    read: fn(&Path) -> Option<T>,
) -> Option<(PathBuf, T)> {
    let path = canonical(app, w, directory).await?;
    let (scope, opened) = (app.scope.clone(), w.path.clone());
    tokio::task::spawn_blocking(move || {
        let seen = read(&path)?;
        (path.starts_with(&scope) && ownership::plain_subfolder(&scope, &opened, &path)).then_some((path, seen))
    })
    .await
    .ok()
    .flatten()
}

/// Whether `directory` is a plain folder inside a checkout of the opened repository.
pub(crate) async fn plain_subfolder(app: &App, w: &Workspace, directory: &str) -> bool {
    checked_subfolder(app, w, directory, |_| Some(())).await.is_some()
}

/// `owns_proof` for the actions of one conversation, which a plain subfolder also offers.
pub(crate) async fn conversation_proof(app: &App, w: &Workspace, directory: &str) -> Result<Option<OwnedProof>, ()> {
    // The opened folder is no subfolder: it costs no extra look at the disk.
    if w.location["directory"] != directory
        && let Some((path, identity)) =
            checked_subfolder(app, w, directory, |path| crate::fs_util::directory_identity(path).ok()).await
    {
        return Ok(Some(OwnedProof::Root { directory: directory.to_owned(), path, identity }));
    }
    super::owns_proof(app, w, directory).await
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
