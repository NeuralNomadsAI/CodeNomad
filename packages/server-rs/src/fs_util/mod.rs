//! Leaf filesystem utilities shared across server domains: lexical path admission,
//! symlink guards, Node-compatible path semantics, containment checks, and host/directory identity.
pub mod ignore;
pub mod links;
pub mod node_path;
pub mod nofollow;
pub mod paths;
pub mod private_io;
pub mod replace;

use crate::{Error, Workspace, error};
use axum::http::StatusCode as Status;
use cap_std::{ambient_authority, fs::Dir};
use std::{
    borrow::Cow,
    io,
    path::{Path, PathBuf},
};

pub const MAX: usize = 5 * 1024 * 1024;

pub(crate) fn invalid() -> Error {
    error(Status::BAD_REQUEST, "Access outside of root is not allowed")
}

pub(crate) fn unavailable() -> Error {
    error(Status::BAD_REQUEST, "Selected path is unavailable")
}

pub(crate) fn io_error(e: io::Error) -> Error {
    if e.kind() == io::ErrorKind::PermissionDenied { invalid() } else { unavailable() }
}

pub(crate) fn not_owned() -> Error {
    error(Status::BAD_REQUEST, "Directory is not owned by this workspace")
}

pub(crate) fn is_missing_or_not_dir(err: &io::Error) -> bool {
    matches!(err.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory)
        || (cfg!(windows) && matches!(err.raw_os_error(), Some(2 | 3 | 267)))
}

#[cfg(windows)]
pub(crate) fn is_windows_device_stem(stem: &str) -> bool {
    let exact = stem.eq_ignore_ascii_case("CON")
        || stem.eq_ignore_ascii_case("PRN")
        || stem.eq_ignore_ascii_case("AUX")
        || stem.eq_ignore_ascii_case("NUL")
        || stem.eq_ignore_ascii_case("CONIN$")
        || stem.eq_ignore_ascii_case("CONOUT$");
    if exact {
        return true;
    }
    stem.get(..3).is_some_and(|prefix| {
        (prefix.eq_ignore_ascii_case("COM") || prefix.eq_ignore_ascii_case("LPT"))
            && matches!(&stem[3..], "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
    })
}

pub(crate) fn check_component(name: &str) -> Result<(), Error> {
    if name.is_empty()
        || matches!(name, "." | "..")
        || name == ".git"
        // APFS and HFS+ are case-insensitive by default.
        || cfg!(target_os = "macos") && name.eq_ignore_ascii_case(".git")
        || name.contains('\0')
    {
        return Err(invalid());
    }
    #[cfg(windows)]
    if name.eq_ignore_ascii_case(".git")
        || name.ends_with(['.', ' '])
        || name.chars().any(|c| c.is_control() || matches!(c, ':' | '*' | '?' | '<' | '>' | '|' | '"'))
        || is_windows_device_stem(name.split('.').next().unwrap_or_default())
    {
        return Err(invalid());
    }
    Ok(())
}

pub(crate) fn slash_path(input: &str) -> String {
    if cfg!(windows) { input.replace('\\', "/") } else { input.to_owned() }
}

pub(crate) fn git_relative_cow(input: &str) -> Result<Cow<'_, str>, Error> {
    if input.len() > 4096 || input.starts_with(std::path::is_separator) {
        return Err(invalid());
    }
    let stripped = input.strip_prefix("./").unwrap_or(input);
    let value = if cfg!(windows) && stripped.contains('\\') {
        Cow::Owned(stripped.replace('\\', "/"))
    } else {
        Cow::Borrowed(stripped)
    };
    for name in value.split('/') {
        check_component(name)?;
    }
    Ok(value)
}

pub(crate) fn git_relative(input: &str) -> Result<String, Error> {
    git_relative_cow(input).map(Cow::into_owned)
}

pub fn relative(input: &str, root: bool) -> Result<String, Error> {
    if root && matches!(input, "" | "." | "./" | "/") {
        return Ok(".".into());
    }
    if input.len() > 4096 || input.starts_with(std::path::is_separator) {
        return Err(invalid());
    }
    let value = slash_path(input.strip_prefix("./").unwrap_or(input));
    for name in value.split('/') {
        check_component(name)?;
    }
    Ok(value)
}

pub fn root(workspace: &Workspace) -> Result<Dir, Error> {
    if paths::canonicalize(&workspace.path).ok().as_ref() != Some(&workspace.path) {
        return Err(invalid());
    }
    Dir::open_ambient_dir(&workspace.path, ambient_authority()).map_err(io_error)
}

pub fn directory(workspace: &Workspace, value: Option<&str>) -> Result<(), Error> {
    if let Some(value) = value {
        let trimmed = value.trim();
        let path = Path::new(trimmed);
        let lexical_ok = paths::under(&workspace.path, path)
            || (cfg!(windows)
                && workspace.path.to_str().is_some_and(paths::unc_share_absolute)
                && paths::local_absolute(trimmed));
        if !path.is_absolute() || !lexical_ok || paths::canonicalize(path).ok().as_ref() != Some(&workspace.path) {
            return Err(not_owned());
        }
    }
    Ok(())
}

pub fn contained(dir: &Dir, path: &str, missing: bool) -> Result<(), Error> {
    // Check all prefixes, even when the last component was deleted from disk.
    let mut prefix = PathBuf::new();
    let mut parts = Path::new(path).components().peekable();
    while let Some(c) = parts.next() {
        prefix.push(c.as_os_str());
        match dir.symlink_metadata(&prefix) {
            Ok(meta) if parts.peek().is_none() && meta.is_symlink() => return Err(invalid()),
            Ok(_) => {
                let target = dir.canonicalize(&prefix).map_err(io_error)?;
                relative(&target.to_string_lossy(), true)?;
            }
            Err(e) if missing && e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(io_error(e)),
        }
    }
    Ok(())
}

pub fn host_identity(path: &Path) -> io::Result<String> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    same_file::Handle::from_path(path)?.hash(&mut h);
    Ok(format!("{:x}", h.finish()))
}

/// Identifies a live directory without opening POSIX FIFOs or symlinks (`lstat` dev/ino on Unix;
/// `symlink_metadata().is_dir()` before `same_file::Handle` on Windows).
pub(crate) fn directory_identity(path: &Path) -> io::Result<String> {
    let meta = std::fs::symlink_metadata(path)?;
    if !meta.is_dir() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "not a directory"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(format!("{:x}:{:x}", meta.dev(), meta.ino()))
    }
    #[cfg(not(unix))]
    {
        host_identity(path)
    }
}
