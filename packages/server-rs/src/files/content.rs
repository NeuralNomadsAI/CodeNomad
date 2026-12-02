//! Raw file-content reads for workspace and filesystem routes:
//! `GET /api/workspaces/:id/files/content` and `GET /api/filesystem/files/content`.
use super::{
    Input, MAX, browse, is_missing_or_not_dir, links, paths, root, select, unavailable, version, workspace_path,
};
use crate::{Error, Shared, error};
use axum::{
    Json,
    extract::{Path as Route, Query, State, rejection::QueryRejection},
    http::StatusCode as Status,
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::json;
use std::{
    io::{self, Read},
    path::{Path, PathBuf},
};

const FILE_TOO_LARGE_MESSAGE: &str = "Selected file is too large to attach";
const FILE_TOO_LARGE_CODE: &str = "file_too_large";
const NOT_A_FILE_MESSAGE: &str = "Selected path is not a file";
const OUTSIDE_ROOT_MESSAGE: &str = "Access outside of root is not allowed";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Encoding {
    Utf8,
    Base64,
}

impl Encoding {
    fn parse(raw: Option<&str>) -> Result<Self, &'static str> {
        match raw {
            None | Some("utf-8") => Ok(Self::Utf8),
            Some("base64") => Ok(Self::Base64),
            Some(_) => Err("Invalid encoding"),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Utf8 => "utf-8",
            Self::Base64 => "base64",
        }
    }
}

fn decode_contents(bytes: Vec<u8>, encoding: Encoding) -> String {
    match encoding {
        Encoding::Base64 => STANDARD.encode(&bytes),
        Encoding::Utf8 => match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(err) => String::from_utf8_lossy(err.as_bytes()).into_owned(),
        },
    }
}

fn too_large_json() -> Error {
    (Status::BAD_REQUEST, Json(json!({ "error": FILE_TOO_LARGE_MESSAGE, "code": FILE_TOO_LARGE_CODE })))
}

#[derive(Deserialize)]
pub struct WorkspaceContentQuery {
    path: Option<String>,
    directory: Option<String>,
    encoding: Option<String>,
    worktree: Option<String>,
}

/// `GET /api/workspaces/:id/files/content`: read a project file as UTF-8 text or base64.
pub async fn workspace_content(
    State(app): State<Shared>,
    Route(id): Route<String>,
    query: Result<Query<WorkspaceContentQuery>, QueryRejection>,
) -> Result<Response, Error> {
    let Query(q) = query.map_err(|_| error(Status::BAD_REQUEST, "Invalid file content request"))?;
    let key = q.path.as_deref().ok_or_else(|| error(Status::BAD_REQUEST, "Path is required"))?;
    let encoding = Encoding::parse(q.encoding.as_deref()).map_err(|msg| error(Status::BAD_REQUEST, msg))?;
    let directory = match q.directory.as_deref() {
        None => None,
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(error(Status::BAD_REQUEST, "Invalid directory"));
            }
            Some(trimmed)
        }
    };
    let worktree = q.worktree.as_deref().map(str::trim).filter(|s| !s.is_empty());

    let w = if directory.is_none()
        && let Some(slug) = worktree
        && slug != "root"
    {
        crate::git::repo(&app, &id, slug).await?
    } else if directory.is_some() {
        let input = Input {
            path: Some(key.to_owned()),
            directory: directory.map(str::to_owned),
            worktree: worktree.map(str::to_owned),
        };
        select(&app, &id, &input).await?
    } else {
        app.workspace(&id)?
    };

    if key.is_empty() {
        return Err(error(Status::BAD_REQUEST, "Path is required"));
    }
    let rel = workspace_path(&w.path, key, false)?;
    let _slot = app.file_reader.acquire().await.map_err(|_| unavailable())?;
    let w_read = w.clone();
    let rel_read = rel.clone();
    let contents = tokio::task::spawn_blocking(move || -> Result<String, Error> {
        root(&w_read)?;
        let bytes = match links::read(&w_read.path, &rel_read, MAX) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => return Err(unavailable()),
            Err(err) if err.1.0["error"] == FILE_TOO_LARGE_MESSAGE => return Err(too_large_json()),
            Err(err) => return Err(err),
        };
        Ok(decode_contents(bytes, encoding))
    })
    .await
    .map_err(|_| unavailable())??;

    app.workspace(&id)?;
    Ok(Json(json!({
        "workspaceId": id,
        "relativePath": key,
        "contents": contents,
        "encoding": encoding.as_str(),
    }))
    .into_response())
}

#[derive(Deserialize)]
pub struct FilesystemContentQuery {
    path: Option<String>,
    encoding: Option<String>,
}

enum FsReadError {
    OutsideRoot,
    NotFile,
    TooLarge,
    Message(&'static str),
    Io(&'static str, PathBuf, io::Error),
}

impl FsReadError {
    fn into_response(self) -> Response {
        let msg = match self {
            Self::OutsideRoot => OUTSIDE_ROOT_MESSAGE.to_owned(),
            Self::NotFile => NOT_A_FILE_MESSAGE.to_owned(),
            Self::TooLarge => FILE_TOO_LARGE_MESSAGE.to_owned(),
            Self::Message(m) => m.to_owned(),
            Self::Io(call, path, err) => browse::node_error(&err, call, &path.to_string_lossy()),
        };
        browse::text(Status::BAD_REQUEST, &msg)
    }
}

/// Read a regular file with stat-first and post-open `fstat` checks plus a hard byte cap.
fn read_bounded_path(path: &Path, max: usize) -> Result<Vec<u8>, FsReadError> {
    let meta = std::fs::metadata(path).map_err(|err| FsReadError::Io("stat", path.to_path_buf(), err))?;
    if !meta.is_file() {
        return Err(FsReadError::NotFile);
    }
    if meta.len() > max as u64 {
        return Err(FsReadError::TooLarge);
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    let file = opts.open(path).map_err(|err| FsReadError::Io("open", path.to_path_buf(), err))?;
    let file_meta = file.metadata().map_err(|err| FsReadError::Io("stat", path.to_path_buf(), err))?;
    if !file_meta.is_file() {
        return Err(FsReadError::NotFile);
    }
    if file_meta.len() > max as u64 {
        return Err(FsReadError::TooLarge);
    }
    let mut bytes = Vec::new();
    file.take(max as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| FsReadError::Io("read", path.to_path_buf(), err))?;
    if bytes.len() > max {
        return Err(FsReadError::TooLarge);
    }
    Ok(bytes)
}

fn resolve_restricted_candidate(root_dir: &Path, input: &str) -> Result<PathBuf, FsReadError> {
    if input.len() > 32_768 || input.contains('\0') || input.starts_with("//") || input.starts_with("\\\\") {
        return Err(FsReadError::OutsideRoot);
    }
    if matches!(input, "." | "./" | "/") {
        return Ok(root_dir.to_path_buf());
    }
    #[cfg(windows)]
    {
        let b = input.as_bytes();
        let has_drive = b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':';
        if has_drive {
            if b.len() < 3 || !matches!(b[2], b'\\' | b'/') {
                return Err(FsReadError::OutsideRoot);
            }
            let normalized = browse::normalize(input);
            let candidate = PathBuf::from(&normalized);
            return if paths::under(root_dir, &candidate) { Ok(candidate) } else { Err(FsReadError::OutsideRoot) };
        }
        if input.starts_with(['/', '\\']) {
            return Err(FsReadError::OutsideRoot);
        }
    }
    #[cfg(not(windows))]
    if input.starts_with('/') {
        let normalized = browse::normalize(input);
        let candidate = PathBuf::from(&normalized);
        return if paths::under(root_dir, &candidate) { Ok(candidate) } else { Err(FsReadError::OutsideRoot) };
    }

    let normalized = input.replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for part in normalized.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err(FsReadError::OutsideRoot);
                }
            }
            other => parts.push(other),
        }
    }
    let candidate = if parts.is_empty() { root_dir.to_path_buf() } else { root_dir.join(parts.join("/")) };
    if !paths::under(root_dir, &candidate) {
        return Err(FsReadError::OutsideRoot);
    }
    Ok(candidate)
}

fn resolve_restricted_file(root_dir: &Path, input: &str) -> Result<PathBuf, FsReadError> {
    let candidate = resolve_restricted_candidate(root_dir, input)?;
    match dunce::canonicalize(&candidate) {
        Ok(canonical) => {
            if !paths::under(root_dir, &canonical) {
                return Err(FsReadError::OutsideRoot);
            }
            Ok(canonical)
        }
        Err(err) if is_missing_or_not_dir(&err) => {
            // Reject escaping/dangling symlinks without leaking whether targets outside root exist.
            if paths::resolve_under(root_dir, &candidate).is_none() {
                return Err(FsReadError::OutsideRoot);
            }
            Err(FsReadError::Io("open", candidate, err))
        }
        Err(err) => Err(FsReadError::Io("open", candidate, err)),
    }
}

fn resolve_unrestricted_file(resolved: &str) -> Result<PathBuf, FsReadError> {
    if resolved == browse::DRIVES {
        return Err(FsReadError::NotFile);
    }
    if !paths::local_absolute(resolved) {
        return Err(FsReadError::Message("Path is not a local file"));
    }
    let candidate = PathBuf::from(resolved);
    let canonical = dunce::canonicalize(&candidate).map_err(|err| FsReadError::Io("open", candidate, err))?;
    if !canonical.to_str().is_some_and(paths::local_absolute) {
        return Err(FsReadError::Message("Path is not a local file"));
    }
    Ok(canonical)
}

/// `GET /api/filesystem/files/content`: read a file under the configured filesystem root
/// (or any local drive in `--unrestricted-root` mode), bounded to 5 MiB.
pub async fn filesystem_content(
    State(app): State<Shared>,
    query: Result<Query<FilesystemContentQuery>, QueryRejection>,
) -> Response {
    let Ok(Query(q)) = query else {
        return browse::text(Status::BAD_REQUEST, "Invalid file content request");
    };
    let Some(raw_path) = q.path.as_deref() else {
        return browse::text(Status::BAD_REQUEST, "Path is required");
    };
    if raw_path.is_empty() {
        return browse::text(Status::BAD_REQUEST, "Path is required");
    }
    let encoding = match Encoding::parse(q.encoding.as_deref()) {
        Ok(encoding) => encoding,
        Err(msg) => return browse::text(Status::BAD_REQUEST, msg),
    };

    if app.unrestricted && (raw_path.starts_with("\\\\") || raw_path.starts_with("//")) {
        return browse::text(Status::BAD_REQUEST, "Path is not a local file");
    }

    let Ok(_slot) = app.file_reader.acquire().await else {
        return browse::text(Status::BAD_REQUEST, "Selected path is unavailable");
    };

    let unrestricted = app.unrestricted;
    let root_dir = app.root.clone();
    let input = raw_path.to_owned();
    let unrestricted_resolved = unrestricted.then(|| browse::resolve_unrestricted(&app, Some(raw_path)));

    let result = tokio::task::spawn_blocking(move || -> Result<(String, String), FsReadError> {
        let target = if let Some(resolved) = unrestricted_resolved {
            resolve_unrestricted_file(&resolved)?
        } else {
            resolve_restricted_file(&root_dir, &input)?
        };
        let bytes = read_bounded_path(&target, MAX)?;
        let tag = version(&bytes);
        let contents = decode_contents(bytes, encoding);
        Ok((contents, tag))
    })
    .await;

    match result {
        Ok(Ok((contents, tag))) => Json(json!({
            "path": raw_path,
            "contents": contents,
            "encoding": encoding.as_str(),
            "version": tag,
        }))
        .into_response(),
        Ok(Err(err)) => err.into_response(),
        Err(_) => browse::text(Status::BAD_REQUEST, "Selected path is unavailable"),
    }
}

#[cfg(test)]
#[path = "content_tests.rs"]
mod tests;
