use super::{LocalPathKeep, LocalPathResult, OpenError, Target, WorkspaceTarget};
use codenomad_client::git::{GitError, Refusal};
use std::{
    io,
    path::{Path, PathBuf},
    sync::Weak,
};

#[cfg(not(windows))]
use super::unix::{launch, launch_local, launch_workspace};
#[cfg(windows)]
use super::windows::{launch, launch_local, launch_workspace};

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

const FILE_READER_TEXT_LIMIT: u64 = 5 * 1024 * 1024;

/// Absolute path on a local disk, excluding network shares (`\\host\share`,
/// `//host/share`) and Windows device or verbatim prefixes (`\\?\`, `\\.\`).
pub(super) fn is_local_disk_path(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        let text = path.to_string_lossy();
        if text.starts_with('\\') || text.starts_with('/') {
            return false;
        }
        let mut components = path.components();
        matches!(components.next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_)))
            && matches!(components.next(), Some(Component::RootDir))
    }
    #[cfg(not(windows))]
    {
        path.is_absolute() && !path.to_string_lossy().starts_with("//")
    }
}

/// Canonicalized path on a local disk, excluding UNC shares (`\\?\UNC\...`,
/// `\\host\share`, `//host/share`), Windows device namespaces (`\\.\CON`,
/// `\\.\NUL`), and non-disk verbatim prefixes (`\\?\Volume{...}`).
pub(super) fn is_canonical_local_disk_path(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        let mut components = path.components();
        matches!(
            components.next(),
            Some(Component::Prefix(prefix))
                if matches!(prefix.kind(), Prefix::VerbatimDisk(_) | Prefix::Disk(_))
        ) && matches!(components.next(), Some(Component::RootDir))
    }
    #[cfg(not(windows))]
    {
        is_local_disk_path(path)
    }
}

/// Whether a file's first bytes read as text, as the file preview decides: no
/// NUL byte and valid UTF-8 (a character cut at a full sample's end still counts).
fn looks_like_text(path: &Path) -> io::Result<bool> {
    use std::io::Read;
    let mut sample = [0u8; 8192];
    let mut file = std::fs::File::open(path)?;
    let mut length = 0;
    while length < sample.len() {
        match file.read(&mut sample[length..])? {
            0 => break,
            read => length += read,
        }
    }
    let bytes = &sample[..length];
    if bytes.contains(&0) {
        return Ok(false);
    }
    Ok(match std::str::from_utf8(bytes) {
        Ok(_) => true,
        Err(error) => error.error_len().is_none() && length == sample.len(),
    })
}

pub(super) fn open_local_path_with(
    path: &str,
    keep: LocalPathKeep,
    launch_default: impl FnOnce(&Path) -> io::Result<()>,
) -> Result<LocalPathResult, String> {
    open_local_path_using(path, keep, Path::canonicalize, launch_default)
}

fn open_local_path_using(
    path: &str,
    keep: LocalPathKeep,
    canonicalize: impl FnOnce(&Path) -> io::Result<PathBuf>,
    launch_default: impl FnOnce(&Path) -> io::Result<()>,
) -> Result<LocalPathResult, String> {
    let path = Path::new(path);
    // Checked before any filesystem access: a UNC path would reach the network.
    if !is_local_disk_path(path) {
        if keep != LocalPathKeep::None {
            return Ok(LocalPathResult::Kept);
        }
        return Err("Only absolute paths on a local disk can be opened".into());
    }
    let selected = match canonicalize(path) {
        Ok(selected) => selected,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(LocalPathResult::Missing);
        }
        Err(error) => return Err(error.to_string()),
    };
    // Re-checked after canonicalize(): Windows symlinks to UNC shares
    // (`\\?\UNC\...`) and DOS reserved device names (`\\.\CON`, `\\.\NUL`)
    // resolve outside the local disk namespace.
    if !is_canonical_local_disk_path(&selected) {
        if keep != LocalPathKeep::None {
            return Ok(LocalPathResult::Kept);
        }
        return Err("Only absolute paths on a local disk can be opened".into());
    }
    let metadata = std::fs::metadata(&selected).map_err(|error| error.to_string())?;
    let folder = metadata.is_dir();
    // A FIFO or device is neither shown nor read: reading one can block forever.
    if !folder && !metadata.is_file() {
        if keep != LocalPathKeep::None {
            return Ok(LocalPathResult::Kept);
        }
        return Err("Only files and folders can be opened".into());
    }
    // The file reader shows text up to the server's 5 MiB read limit.
    let text = !folder
        && keep == LocalPathKeep::Text
        && metadata.len() <= FILE_READER_TEXT_LIMIT
        && looks_like_text(&selected).map_err(|error| error.to_string())?;
    if !folder && (keep == LocalPathKeep::Files || text) {
        return Ok(LocalPathResult::Kept);
    }
    launch_default(&selected).map_err(|error| error.to_string())?;
    Ok(LocalPathResult::Opened)
}

pub async fn open_local_path(
    path: String,
    keep: LocalPathKeep,
    owner: Weak<()>,
) -> Result<LocalPathResult, String> {
    tokio::task::spawn_blocking(move || {
        open_local_path_with(&path, keep, |selected| {
            if owner.strong_count() == 0 {
                return Ok(());
            }
            launch_local(selected, &owner)
        })
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(test)]
mod tests;
