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
use cap_std::{ambient_authority, fs::Dir};
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::VecDeque,
    ffi::OsString,
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

const FILE_TOO_LARGE_MESSAGE: &str = "Selected file is too large to attach";
const FILE_TOO_LARGE_CODE: &str = "file_too_large";
const NOT_A_FILE_MESSAGE: &str = "Selected path is not a file";
const OUTSIDE_ROOT_MESSAGE: &str = "Access outside of root is not allowed";
const NOT_LOCAL_FILE_MESSAGE: &str = "Path is not a local file";
const TOO_MANY_LINKS_MESSAGE: &str = "Too many symbolic links";
const MAX_SYMLINK_HOPS: usize = 40;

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
    let _slot = app.file_reader.acquire().await.map_err(|_| unavailable())?;
    let w_read = w.clone();
    let key_read = key.to_owned();
    let contents = tokio::task::spawn_blocking(move || -> Result<String, Error> {
        root(&w_read)?;
        let rel = workspace_path(&w_read.path, &key_read, false)?;
        let bytes = match links::read(&w_read.path, &rel, MAX) {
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

#[derive(Debug)]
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

fn scope_violation(confined_root: Option<&Path>) -> FsReadError {
    if confined_root.is_some() { FsReadError::OutsideRoot } else { FsReadError::Message(NOT_LOCAL_FILE_MESSAGE) }
}

fn is_link_metadata(meta: &std::fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    false
}

fn is_link_open_error(err: &io::Error) -> bool {
    #[cfg(unix)]
    if err.raw_os_error() == Some(libc::ELOOP) {
        return true;
    }
    let _ = err;
    false
}

fn is_dir_open_error(err: &io::Error) -> bool {
    #[cfg(unix)]
    if err.raw_os_error() == Some(libc::EISDIR) {
        return true;
    }
    err.kind() == io::ErrorKind::IsADirectory
}

#[cfg(windows)]
fn verify_handle_final_path(file: &std::fs::File, confined_root: Option<&Path>) -> Result<(), FsReadError> {
    use std::os::windows::{ffi::OsStringExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{FILE_NAME_NORMALIZED, GetFinalPathNameByHandleW};

    let handle = file.as_raw_handle();
    let mut buf = vec![0u16; 260];
    let len = loop {
        // SAFETY: `handle` is live for the duration of `file` and `buf` has capacity `buf.len()`.
        let n = unsafe { GetFinalPathNameByHandleW(handle, buf.as_mut_ptr(), buf.len() as u32, FILE_NAME_NORMALIZED) };
        if n == 0 {
            return Err(scope_violation(confined_root));
        }
        if (n as usize) < buf.len() {
            break n as usize;
        }
        buf.resize(n as usize + 1, 0);
    };
    let final_os = OsString::from_wide(&buf[..len]);
    let resolved = paths::simplify(Path::new(&final_os));
    let Some(resolved_str) = resolved.to_str() else {
        return Err(scope_violation(confined_root));
    };
    if let Some(root_dir) = confined_root {
        if !paths::under(root_dir, &resolved) {
            return Err(FsReadError::OutsideRoot);
        }
    } else if !paths::local_absolute(resolved_str) {
        return Err(FsReadError::Message(NOT_LOCAL_FILE_MESSAGE));
    }
    Ok(())
}

/// Verify an already-opened handle (post-open `fstat`, Windows reparse/final-path guard) and read bounded bytes.
fn checked_file(
    file: std::fs::File,
    shown: &Path,
    confined_root: Option<&Path>,
    max: usize,
) -> Result<std::fs::File, FsReadError> {
    let file_meta = file.metadata().map_err(|err| FsReadError::Io("stat", shown.to_path_buf(), err))?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if file_meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(scope_violation(confined_root));
        }
        verify_handle_final_path(&file, confined_root)?;
    }
    #[cfg(not(windows))]
    let _ = confined_root;
    if !file_meta.is_file() {
        return Err(FsReadError::NotFile);
    }
    if file_meta.len() > max as u64 {
        return Err(FsReadError::TooLarge);
    }
    Ok(file)
}

#[derive(Clone, Debug)]
enum WalkComponent {
    Parent,
    Normal(OsString),
}

enum ParsedLinkTarget {
    Absolute { base: PathBuf, tail: Vec<WalkComponent>, trailing_sep: bool },
    Relative { tail: Vec<WalkComponent>, trailing_sep: bool },
}

fn strip_root_normal_components(root_dir: &Path, path: &Path) -> Option<Vec<OsString>> {
    if !paths::under(root_dir, path) {
        return None;
    }
    let root_len = root_dir.components().count();
    let mut out = Vec::new();
    for comp in path.components().skip(root_len) {
        match comp {
            Component::Normal(seg) => out.push(seg.to_os_string()),
            Component::CurDir => {}
            _ => return None,
        }
    }
    Some(out)
}

fn strip_root_prefix_components(root_dir: &Path, path: &Path) -> Option<Vec<WalkComponent>> {
    let mut parts = path.components();
    for expected in root_dir.components() {
        let actual = parts.next()?;
        if !paths::same_component(expected, actual) {
            return None;
        }
    }
    let mut tail = Vec::new();
    for comp in parts {
        match comp {
            Component::Normal(seg) => tail.push(WalkComponent::Normal(seg.to_os_string())),
            Component::ParentDir => tail.push(WalkComponent::Parent),
            Component::CurDir => {}
            _ => return None,
        }
    }
    Some(tail)
}

/// Validate a symlink/junction target strictly before issuing any OS call against it.
/// Refuses verbatim/device/pipe prefixes, ADS, drive/root-relative forms, out-of-root targets,
/// and any UNC target outside a confined UNC root.
fn parse_link_target(target: &Path, confined_root: Option<&Path>) -> Result<ParsedLinkTarget, FsReadError> {
    let simplified = paths::simplify(target);
    let Some(raw) = simplified.to_str() else {
        return Err(scope_violation(confined_root));
    };
    if raw.is_empty() || raw.len() > 32_768 || raw.contains('\0') || raw.starts_with("//") {
        return Err(scope_violation(confined_root));
    }
    #[cfg(not(windows))]
    if raw.starts_with("\\\\") {
        return Err(scope_violation(confined_root));
    }
    let trailing_sep = raw.ends_with('/') || (cfg!(windows) && raw.ends_with('\\'));

    #[cfg(windows)]
    let is_absolute = {
        let b = raw.as_bytes();
        let has_drive = b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':';
        if has_drive {
            if b.len() < 3 || !matches!(b[2], b'\\' | b'/') || raw[2..].contains(':') {
                return Err(scope_violation(confined_root));
            }
            true
        } else if confined_root.is_some_and(|r| r.to_str().is_some_and(paths::unc_share_absolute))
            && paths::unc_share_absolute(raw)
        {
            true
        } else if raw.starts_with(['\\', '/']) || raw.contains(':') {
            return Err(scope_violation(confined_root));
        } else {
            false
        }
    };
    #[cfg(not(windows))]
    let is_absolute = raw.starts_with('/');

    if is_absolute {
        let lex = browse::normalize(raw);
        if let Some(root_dir) = confined_root {
            if !paths::under(root_dir, Path::new(&lex)) {
                return Err(FsReadError::OutsideRoot);
            }
            let tail = strip_root_prefix_components(root_dir, &simplified).ok_or(FsReadError::OutsideRoot)?;
            return Ok(ParsedLinkTarget::Absolute { base: root_dir.to_path_buf(), tail, trailing_sep });
        }
        if !paths::local_absolute(&lex) {
            return Err(FsReadError::Message(NOT_LOCAL_FILE_MESSAGE));
        }
        let mut base = PathBuf::new();
        let mut tail = Vec::new();
        for comp in simplified.components() {
            match comp {
                Component::Prefix(p) => base.push(p.as_os_str()),
                Component::RootDir => base.push(comp.as_os_str()),
                Component::CurDir => {}
                Component::ParentDir => tail.push(WalkComponent::Parent),
                Component::Normal(seg) => tail.push(WalkComponent::Normal(seg.to_os_string())),
            }
        }
        return Ok(ParsedLinkTarget::Absolute { base, tail, trailing_sep });
    }

    let mut tail = Vec::new();
    for comp in simplified.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => tail.push(WalkComponent::Parent),
            Component::Normal(seg) => tail.push(WalkComponent::Normal(seg.to_os_string())),
            Component::Prefix(_) | Component::RootDir => return Err(scope_violation(confined_root)),
        }
    }
    Ok(ParsedLinkTarget::Relative { tail, trailing_sep })
}

/// Walk path components hop-by-hop with `symlink_metadata` + `read_link` before any `canonicalize` or `open`,
/// preventing SMB/pipe I/O on link targets and blocking out-of-root permission oracles.
fn walk_local_links(candidate: &Path, confined_root: Option<&Path>, max: usize) -> Result<PathBuf, FsReadError> {
    let (mut cur, mut pending): (PathBuf, VecDeque<WalkComponent>) = if let Some(root_dir) = confined_root {
        let initial = strip_root_normal_components(root_dir, candidate).ok_or(FsReadError::OutsideRoot)?;
        (root_dir.to_path_buf(), initial.into_iter().map(WalkComponent::Normal).collect())
    } else {
        let mut base = PathBuf::new();
        let mut queue = VecDeque::new();
        for comp in candidate.components() {
            match comp {
                Component::Prefix(p) => base.push(p.as_os_str()),
                Component::RootDir => base.push(comp.as_os_str()),
                Component::CurDir => {}
                Component::Normal(seg) => queue.push_back(WalkComponent::Normal(seg.to_os_string())),
                Component::ParentDir => return Err(FsReadError::Message(NOT_LOCAL_FILE_MESSAGE)),
            }
        }
        (base, queue)
    };

    if pending.is_empty() {
        return Err(FsReadError::NotFile);
    }

    let mut hops_left = MAX_SYMLINK_HOPS;
    let mut followed_link = false;

    while let Some(comp) = pending.pop_front() {
        match comp {
            WalkComponent::Parent => {
                if let Some(root_dir) = confined_root {
                    if cur == root_dir || !cur.pop() || !paths::under(root_dir, &cur) {
                        return Err(FsReadError::OutsideRoot);
                    }
                } else {
                    cur.pop();
                }
            }
            WalkComponent::Normal(seg) => {
                cur.push(&seg);
                let Some(cur_str) = cur.to_str() else {
                    return Err(scope_violation(confined_root));
                };
                if let Some(root_dir) = confined_root {
                    if !paths::under(root_dir, &cur) {
                        return Err(FsReadError::OutsideRoot);
                    }
                } else if !paths::local_absolute(cur_str) {
                    return Err(FsReadError::Message(NOT_LOCAL_FILE_MESSAGE));
                }

                let meta = match std::fs::symlink_metadata(&cur) {
                    Ok(meta) => meta,
                    Err(err) => {
                        if confined_root.is_some() && followed_link {
                            return Err(FsReadError::OutsideRoot);
                        }
                        return Err(FsReadError::Io("open", cur, err));
                    }
                };

                if is_link_metadata(&meta) {
                    followed_link = true;
                    let Some(next_hops) = hops_left.checked_sub(1) else {
                        return Err(if confined_root.is_some() {
                            FsReadError::OutsideRoot
                        } else {
                            FsReadError::Message(TOO_MANY_LINKS_MESSAGE)
                        });
                    };
                    hops_left = next_hops;
                    let target = std::fs::read_link(&cur).map_err(|_| scope_violation(confined_root))?;
                    let parsed = parse_link_target(&target, confined_root)?;
                    let (tail, trailing_sep) = match parsed {
                        ParsedLinkTarget::Absolute { base, tail, trailing_sep } => {
                            cur = base;
                            (tail, trailing_sep)
                        }
                        ParsedLinkTarget::Relative { tail, trailing_sep } => {
                            cur.pop();
                            (tail, trailing_sep)
                        }
                    };
                    if trailing_sep && pending.is_empty() {
                        return Err(FsReadError::NotFile);
                    }
                    for item in tail.into_iter().rev() {
                        pending.push_front(item);
                    }
                    continue;
                }

                if !pending.is_empty() {
                    if !meta.is_dir() {
                        if confined_root.is_some() && followed_link {
                            return Err(FsReadError::OutsideRoot);
                        }
                        return Err(FsReadError::Io("open", cur, io::Error::from(io::ErrorKind::NotADirectory)));
                    }
                    continue;
                }

                if !meta.is_file() {
                    return Err(FsReadError::NotFile);
                }
                if meta.len() > max as u64 {
                    return Err(FsReadError::TooLarge);
                }
                return Ok(cur);
            }
        }
    }

    Err(FsReadError::NotFile)
}

fn resolve_restricted_candidate(root_dir: &Path, input: &str) -> Result<PathBuf, FsReadError> {
    if input.len() > 32_768 || input.contains('\0') || input.starts_with("//") {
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
        if paths::valid_unc_prefix(input) {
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

    let mut parts: Vec<&str> = Vec::new();
    for part in input.split(std::path::is_separator) {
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

fn open_restricted_file(root_dir: &Path, input: &str, max: usize) -> Result<std::fs::File, FsReadError> {
    if paths::canonicalize(root_dir).ok().as_deref() != Some(root_dir) {
        return Err(FsReadError::OutsideRoot);
    }
    let candidate = resolve_restricted_candidate(root_dir, input)?;
    let resolved = walk_local_links(&candidate, Some(root_dir), max)?;
    let rel_parts = strip_root_normal_components(root_dir, &resolved).ok_or(FsReadError::OutsideRoot)?;
    if rel_parts.is_empty() {
        return Err(FsReadError::NotFile);
    }
    let mut rel = PathBuf::new();
    for seg in rel_parts {
        rel.push(seg);
    }

    let dir = Dir::open_ambient_dir(root_dir, ambient_authority()).map_err(|_| FsReadError::OutsideRoot)?;
    let mut cap_opts = cap_std::fs::OpenOptions::new();
    cap_opts.read(true);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        cap_opts.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY | libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use cap_std::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        cap_opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = match dir.open_with(&rel, &cap_opts) {
        Ok(file) => file.into_std(),
        Err(err) if is_link_open_error(&err) => return Err(FsReadError::OutsideRoot),
        Err(err) if is_dir_open_error(&err) => return Err(FsReadError::NotFile),
        Err(err) if is_missing_or_not_dir(&err) => return Err(FsReadError::Io("open", resolved, err)),
        Err(err) => {
            if let Ok(meta) = dir.symlink_metadata(&rel) {
                if meta.is_symlink() {
                    return Err(FsReadError::OutsideRoot);
                }
                if !meta.is_file() {
                    return Err(FsReadError::NotFile);
                }
            }
            return Err(FsReadError::Io("open", resolved, err));
        }
    };
    checked_file(file, &resolved, Some(root_dir), max)
}

fn open_unrestricted_file(resolved_input: &str, max: usize) -> Result<std::fs::File, FsReadError> {
    if resolved_input == browse::DRIVES {
        return Err(FsReadError::NotFile);
    }
    if !paths::local_absolute(resolved_input) {
        return Err(FsReadError::Message(NOT_LOCAL_FILE_MESSAGE));
    }
    let candidate = PathBuf::from(resolved_input);
    let resolved = walk_local_links(&candidate, None, max)?;

    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY | libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = match opts.open(&resolved) {
        Ok(file) => file,
        Err(err) if is_link_open_error(&err) => return Err(FsReadError::Message(NOT_LOCAL_FILE_MESSAGE)),
        Err(err) if is_dir_open_error(&err) => return Err(FsReadError::NotFile),
        Err(err) => return Err(FsReadError::Io("open", resolved, err)),
    };
    checked_file(file, &resolved, None, max)
}

pub(super) fn open_host(app: &crate::App, path: &str, max: usize) -> Result<std::fs::File, Response> {
    if path.is_empty() {
        return Err(browse::text(Status::BAD_REQUEST, "Path is required"));
    }
    if app.unrestricted {
        if path.starts_with("\\\\") || path.starts_with("//") {
            return Err(browse::text(Status::BAD_REQUEST, NOT_LOCAL_FILE_MESSAGE));
        }
        open_unrestricted_file(&browse::resolve_unrestricted(app, Some(path)), max)
    } else {
        open_restricted_file(&app.root, path, max)
    }
    .map_err(FsReadError::into_response)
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

    let Ok(_slot) = app.file_reader.acquire().await else {
        return browse::text(Status::BAD_REQUEST, "Selected path is unavailable");
    };

    let owner = app.clone();
    let input = raw_path.to_owned();
    let result = tokio::task::spawn_blocking(move || -> Result<(String, String), Response> {
        let file = open_host(&owner, &input, MAX)?;
        let mut bytes = Vec::new();
        file.take(MAX as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|err| FsReadError::Io("read", input.into(), err).into_response())?;
        if bytes.len() > MAX {
            return Err(FsReadError::TooLarge.into_response());
        }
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
        Ok(Err(response)) => response,
        Err(_) => browse::text(Status::BAD_REQUEST, "Selected path is unavailable"),
    }
}

#[cfg(test)]
#[path = "content_tests.rs"]
mod tests;
