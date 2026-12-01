use super::{OpenError, Target, WorkspaceTarget};
use codenomad_client::git::{GitError, Refusal};
use std::{
    io,
    path::{Path, PathBuf},
    sync::Weak,
};

#[cfg(not(windows))]
use super::unix::{launch, launch_workspace};
#[cfg(windows)]
use super::windows::{launch, launch_workspace};

fn checkout_error(error: &codenomad_client::history::Error) -> OpenError {
    if let Some(git_error) = error.downcast_ref::<GitError>() {
        match git_error {
            GitError::CheckoutUnavailable => OpenError::CheckoutUnavailable,
            _ => OpenError::Failed,
        }
    } else if let Some(refusal) = error.downcast_ref::<Refusal>() {
        match refusal.status {
            403 | 404 => OpenError::CheckoutUnavailable,
            409 => OpenError::WorktreeChanged,
            _ => OpenError::Failed,
        }
    } else {
        OpenError::ConnectionFailed
    }
}

async fn checkout(
    backend: crate::backend::Backend,
    slug: &str,
    expected: Option<&str>,
) -> Result<String, OpenError> {
    let path = backend
        .workspace_checkout(slug)
        .await
        .map_err(|error| checkout_error(&error))?;
    if expected.is_some_and(|expected| !codenomad_client::same_server_path(&path, expected)) {
        return Err(OpenError::WorktreeChanged);
    }
    Ok(path)
}

pub async fn open(
    backend: crate::backend::Backend,
    slug: String,
    directory: String,
    path: String,
    target: Target,
    owner: Weak<()>,
) -> Result<(), OpenError> {
    let checkout = checkout(backend, &slug, Some(&directory)).await?;
    tokio::task::spawn_blocking(move || {
        let (root, selected) = resolve(Path::new(&checkout), &path)?;
        if owner.strong_count() == 0 {
            return Ok(());
        }
        launch(&root, &selected, target, &owner)
    })
    .await
    .map_err(|_| OpenError::Failed)?
    .map_err(|_| OpenError::Failed)
}

pub async fn open_workspace(
    backend: crate::backend::Backend,
    slug: String,
    expected_root: Option<String>,
    target: WorkspaceTarget,
    owner: Weak<()>,
) -> Result<(), OpenError> {
    let checkout = checkout(backend, &slug, expected_root.as_deref()).await?;
    tokio::task::spawn_blocking(move || {
        let folder = resolve_root(Path::new(&checkout))?;
        if owner.strong_count() == 0 {
            return Ok(());
        }
        launch_workspace(&folder, target, &owner)
    })
    .await
    .map_err(|_| OpenError::Failed)?
    .map_err(|_| OpenError::Failed)
}

fn resolve_root(root: &Path) -> io::Result<PathBuf> {
    if !root.is_absolute() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let canonical = root.canonicalize()?;
    if !canonical.is_dir() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    Ok(canonical)
}

fn resolve(root: &Path, path: &str) -> io::Result<(PathBuf, PathBuf)> {
    use std::path::Component::Normal;
    if path.contains(['\\', '\0'])
        || cfg!(windows) && path.contains(':')
        || path.split('/').any(|part| matches!(part, "" | "." | ".."))
        || !Path::new(path)
            .components()
            .all(|part| matches!(part, Normal(_)))
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let root = resolve_root(root)?;
    let selected = root.join(path).canonicalize()?;
    if selected == root || !selected.starts_with(&root) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok((root, selected))
}

#[cfg(test)]
mod tests;
