use crate::{
    State, files, git,
    platform::workspace_open::{self, LocalPathKeep},
};
use rune_theme_codenomad::markdown::bare_paths::split_line_anchor;
use std::borrow::Cow;

pub(super) fn can_open_local_paths(s: &State) -> bool {
    workspace_open::AVAILABLE
        && files::is_local(s)
        && s.screen
            .launcher()
            .is_none_or(|l| l.local_connection() && !l.authentication_required)
        && s.workspace.as_ref().is_none_or(|ui| {
            ui.active_workspace()
                .is_some_and(|(_, saved)| saved.backend_id.is_none())
        })
}

pub(super) fn scope_dirs(s: &State) -> Option<(String, String)> {
    let (backend, host) = git::file_link_scope(s)?;
    let native = backend.session_directory.as_deref().unwrap_or(host);
    Some((native.to_owned(), host.to_owned()))
}

pub(super) fn open(s: &mut State, href: &str, external: bool) -> bool {
    let scope = git::file_link_scope(s).map(|(backend, host)| {
        (
            backend.clone(),
            backend
                .session_directory
                .as_deref()
                .unwrap_or(host)
                .to_owned(),
            host.to_owned(),
        )
    });
    let (_, line_target) = split_line_anchor(href.trim());
    let worktree_path = scope
        .as_ref()
        .and_then(|(_, native, host)| path_in_scope(native, host, href));
    let local = can_open_local_paths(s)
        .then(|| {
            let scope_refs = scope
                .as_ref()
                .map(|(_, native, host)| (native.as_str(), host.as_str()));
            local_link_path(href, scope_refs)
        })
        .flatten();
    let Some(local_path) = local else {
        if external {
            return false;
        }
        let (Some((backend, _, host)), Some(path)) = (scope, worktree_path) else {
            return false;
        };
        return files::open_session_path_at(s, &backend, host, path, line_target);
    };
    let is_file_url = local_file_url_path(href).is_some();
    let fallback = (!external && !is_file_url)
        .then(|| {
            let (backend, _, host) = scope?;
            let path = worktree_path?;
            let can_preview = files::can_preview_backend(s, &backend);
            can_preview.then_some((backend, host, path, line_target))
        })
        .flatten();
    let keep = match &fallback {
        None => LocalPathKeep::None,
        Some((_, _, path, _)) if is_preview_image(path) => LocalPathKeep::Files,
        Some(_) => LocalPathKeep::Text,
    };
    (s.workspace_open.open_local_path_fn())(s, local_path, keep, fallback);
    true
}

pub(in crate::chat) fn open_native(s: &mut State, path: &str) -> bool {
    open_resolved(s, &literal(path))
}

pub(in crate::chat) fn native_file(s: &State, path: &str) -> Option<String> {
    let (backend, directory) = git::file_link_scope(s)?;
    path_in_scope(
        backend.session_directory.as_deref().unwrap_or(directory),
        directory,
        &literal(path),
    )
}

/// A local path formatted as its platform writes it: backslashes after a Windows drive letter.
pub(crate) fn display_path(path: &str) -> String {
    if matches!(path.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic()) {
        path.replace('/', "\\")
    } else {
        path.to_owned()
    }
}

fn is_preview_image(path: &str) -> bool {
    matches!(
        files::document::content(path, &[]),
        files::document::Content::Image(_)
    )
}

fn literal(path: &str) -> String {
    path.replace('%', "%25")
        .replace('#', "%23")
        .replace(':', "%3A")
}

fn open_resolved(s: &mut State, href: &str) -> bool {
    let Some((backend, directory)) = git::file_link_scope(s) else {
        return false;
    };
    let native = backend.session_directory.as_deref().unwrap_or(directory);
    let Some(path) = path_in_scope(native, directory, href) else {
        return false;
    };
    let (backend, directory) = (backend.clone(), directory.to_owned());
    files::open_session_path(s, &backend, directory, path)
}

/// The href as a scope-relative path for the transcript's session and worktree
/// directories. Transcript scopes are POSIX- or drive-rooted: a UNC-rooted scope
/// directory resolves nothing, while the reader's scoped resolution admits UNC
/// shares.
pub(super) fn path_in_scope(native: &str, directory: &str, href: &str) -> Option<String> {
    let unc_rooted = |scope: &str| scope.replace('\\', "/").starts_with("//");
    if !unc_rooted(native)
        && let Some(path) = resolve(href, native)
    {
        return Some(path);
    }
    (!unc_rooted(directory) && directory != native)
        .then(|| resolve(href, directory))
        .flatten()
}

fn trim_trailing_slashes(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    let mut trimmed = normalized.as_str();
    while trimmed.ends_with('/') {
        trimmed = &trimmed[..trimmed.len() - 1];
    }
    trimmed.to_owned()
}

fn is_absolute_local(path: &str) -> bool {
    path.starts_with('/') || is_windows_drive(path)
}

pub(super) fn project_link_path(href: &str) -> Option<String> {
    let trimmed = href.trim();
    if trimmed.len() > 32768 || trimmed.is_empty() {
        return None;
    }
    let href = trimmed.split('#').next()?;
    let (href, _) = split_line_anchor(href);
    if href.is_empty() {
        return None;
    }
    let raw = href.replace('\\', "/");
    if non_file(&raw) {
        return None;
    }
    let decoded = decode(&raw);
    let path = decoded.replace('\\', "/");
    if path.is_empty() || non_file(&path) {
        return None;
    }
    // Trailing separators go, except a filesystem root's (`/`, `C:/`); `./`
    // alone names the base directory itself.
    if path
        .strip_prefix('.')
        .is_some_and(|rest| rest.bytes().all(|b| b == b'/'))
    {
        return Some(".".into());
    }
    let mut cleaned = path.as_str();
    while let Some(rest) = cleaned.strip_prefix("./") {
        cleaned = rest;
    }
    if cleaned.is_empty() {
        return Some(".".into());
    }
    while cleaned.ends_with('/') && cleaned.len() > 1 {
        let before = cleaned.as_bytes()[cleaned.len() - 2];
        if before == b'/' || before == b':' {
            break;
        }
        cleaned = &cleaned[..cleaned.len() - 1];
    }
    (!cleaned.is_empty()).then(|| cleaned.to_owned())
}

/// The absolute local path a link names, or `None`: a `file:` URL, a path
/// inside the worktree (written in the host's or the service's namespace,
/// mapped onto the host directory), another absolute path, or a path relative
/// to the session's directory.
pub(super) fn local_link_path(href: &str, scope: Option<(&str, &str)>) -> Option<String> {
    let directory = scope.map(|(_, host)| trim_trailing_slashes(host));
    let service = scope.map(|(native, _)| trim_trailing_slashes(native));
    // A service-namespace path (WSL) at or under the worktree names the host directory.
    let on_host = |path: String| -> String {
        let (Some(dir), Some(svc)) = (directory.as_deref(), service.as_deref()) else {
            return path;
        };
        if svc.is_empty() || svc == dir {
            return path;
        }
        if path == svc {
            return dir.to_owned();
        }
        if let Some(tail) = path.strip_prefix(svc).filter(|t| t.starts_with('/')) {
            return format!("{dir}{tail}");
        }
        path
    };
    if let Some(url) = local_file_url_path(href) {
        return Some(on_host(url));
    }
    if let Some((native, host)) = scope
        && let Some(project) = path_in_scope(native, host, href)
        && let Some(dir) = directory.as_deref()
    {
        return Some(format!("{dir}/{project}"));
    }
    let path = project_link_path(href)?;
    if is_absolute_local(&path) {
        return Some(on_host(path));
    }
    directory.map(|dir| format!("{dir}/{path}"))
}

pub(super) fn help_for_scope(
    href: &str,
    local_enabled: bool,
    scope: Option<(&str, &str)>,
) -> Option<String> {
    use crate::strings::t;
    if local_enabled {
        let local = local_link_path(href, scope)?;
        let suffix = if local_file_url_path(href).is_some() {
            t("markdown.link.systemOpens")
        } else {
            t("markdown.link.pathOpens")
        };
        return Some(format!("{}\n{suffix}", display_path(&local)));
    }
    let (native, host) = scope?;
    path_in_scope(native, host, href).map(|_| t("markdown.link.fileOpens").into())
}

/// The href as a path relative to the absolute `base`, when the destination stays
/// lexically inside `base`: `file:` URLs decode to a host path, absolute paths must
/// share the base's root, and scheme-like hrefs (`http:`, `javascript:`, …) are rejected.
fn resolve(href: &str, base: &str) -> Option<String> {
    resolve_scoped(href, base, base)
}

/// [`resolve`] with the resolution base and the containment root apart: the href resolves
/// against `base` (at or under the absolute `scope`) and the destination must stay inside
/// `scope`, so a document's `..` can climb to the scope without leaving it. The containment
/// root is the filesystem root, a drive, or a UNC share; `..` clamps at it.
pub(crate) fn resolve_scoped(href: &str, base: &str, scope: &str) -> Option<String> {
    let trimmed = href.trim();
    if trimmed.len() > 32768 || trimmed.is_empty() {
        return None;
    }
    let path = if trimmed
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file:"))
    {
        local_file_url_path(trimmed)?
    } else {
        let href = trimmed.split('#').next()?;
        let (href, _) = split_line_anchor(href);
        if href.is_empty() {
            return None;
        }
        let raw = href.replace('\\', "/");
        if non_file(&raw) {
            return None;
        }
        let decoded = decode(&raw);
        let path = decoded.replace('\\', "/");
        if path.is_empty() || non_file(&path) {
            return None;
        }
        path
    };

    let base = base.replace('\\', "/");
    let (root, base) = scope_prefix(&base);
    if root.is_empty() || base.starts_with('/') {
        return None;
    }
    let scope = scope.replace('\\', "/");
    let (scope_root, scope) = scope_prefix(&scope);
    if !root.eq_ignore_ascii_case(scope_root) || scope.starts_with('/') {
        return None;
    }
    let (other_root, path) = prefix(&path);
    let resolved = if other_root.is_empty() {
        normalize(base.split('/').chain(path.split('/')))
    } else if root.eq_ignore_ascii_case(other_root) {
        normalize(path.split('/'))
    } else {
        return None;
    };
    let scope = normalize(scope.split('/'));
    let inside = resolved.len() > scope.len()
        && scope.iter().zip(&resolved).all(|(a, b)| {
            if root == "/" {
                a == b
            } else {
                a.to_lowercase() == b.to_lowercase()
            }
        });
    inside.then(|| resolved[scope.len()..].join("/"))
}

fn is_windows_drive(path: &str) -> bool {
    matches!(
        path.as_bytes(),
        [letter, b':', b'/' | b'\\', ..] if letter.is_ascii_alphabetic()
    )
}

fn local_file_url_path(href: &str) -> Option<String> {
    let href = href.trim();
    if href.len() > 32768 || href.is_empty() {
        return None;
    }
    let rest = href
        .get(..5)
        .filter(|prefix| prefix.eq_ignore_ascii_case("file:"))
        .map(|_| &href[5..])?;
    let after_authority = if let Some(after_slashes) = rest.strip_prefix("//") {
        if let Some(after_localhost) = after_slashes
            .get(..9)
            .filter(|host| host.eq_ignore_ascii_case("localhost"))
            .map(|_| &after_slashes[9..])
            .filter(|tail| tail.starts_with('/') || is_windows_drive(tail))
        {
            after_localhost
        } else if after_slashes.starts_with('/') || is_windows_drive(after_slashes) {
            after_slashes
        } else {
            return None;
        }
    } else if rest.starts_with('/') || is_windows_drive(rest) {
        rest
    } else {
        return None;
    };
    let head = after_authority.split(['?', '#']).next()?;
    let encoded = head.replace('\\', "/");
    if encoded.chars().any(char::is_control) {
        return None;
    }
    let bytes = encoded.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let (Some(&a), Some(&b)) = (bytes.get(i + 1), bytes.get(i + 2)) else {
                return None;
            };
            if !a.is_ascii_hexdigit() || !b.is_ascii_hexdigit() {
                return None;
            }
            let pair = [a.to_ascii_lowercase(), b.to_ascii_lowercase()];
            if matches!(pair, [b'0', b'0'] | [b'2', b'f'] | [b'5', b'c']) {
                return None;
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    let decoded = percent_encoding::percent_decode_str(&encoded)
        .decode_utf8()
        .ok()?;
    if decoded.chars().any(char::is_control) {
        return None;
    }
    let path = decoded
        .strip_prefix('/')
        .filter(|tail| is_windows_drive(tail))
        .unwrap_or(&decoded);
    let valid_root = (path.starts_with('/') && !path.starts_with("//")) || is_windows_drive(path);
    valid_root.then(|| path.to_owned())
}

fn prefix(path: &str) -> (&str, &str) {
    if let Some(tail) = path.strip_prefix('/') {
        ("/", tail)
    } else if let [letter, b':', b'/', ..] = path.as_bytes()
        && letter.is_ascii_alphabetic()
    {
        (&path[..2], &path[3..])
    } else {
        ("", path)
    }
}

/// The containment root of an absolute base or scope: `//server/share` for a UNC
/// path, otherwise [`prefix`]'s POSIX or drive root. A malformed UNC root (`//`,
/// `//server`) yields an empty root, which [`resolve_scoped`] rejects.
fn scope_prefix(path: &str) -> (&str, &str) {
    let Some(tail) = path.strip_prefix("//") else {
        return prefix(path);
    };
    let mut parts = tail.splitn(3, '/');
    let (Some(server), Some(share)) = (parts.next(), parts.next()) else {
        return ("", path);
    };
    if server.is_empty() || share.is_empty() {
        return ("", path);
    }
    let end = 2 + server.len() + 1 + share.len();
    let rest = path[end..].strip_prefix('/').unwrap_or(&path[end..]);
    (&path[..end], rest)
}

fn non_file(path: &str) -> bool {
    path.starts_with("//")
        || path.chars().any(char::is_control)
        || prefix(path).0.is_empty()
            && path.split_once(':').is_some_and(|(scheme, _)| {
                scheme
                    .as_bytes()
                    .first()
                    .is_some_and(u8::is_ascii_alphabetic)
                    && scheme
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'-' | b'.'))
            })
}

fn decode(path: &str) -> Cow<'_, str> {
    let mut bytes = path.as_bytes();
    while let Some(i) = bytes.iter().position(|c| *c == b'%') {
        if !bytes
            .get(i + 1..i + 3)
            .is_some_and(|pair| pair.iter().all(u8::is_ascii_hexdigit))
        {
            return Cow::Borrowed(path);
        }
        bytes = &bytes[i + 3..];
    }
    percent_encoding::percent_decode_str(path)
        .decode_utf8()
        .unwrap_or(Cow::Borrowed(path))
}

fn normalize<'a>(parts: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut normalized = Vec::new();
    for part in parts {
        match part {
            "." | "" => (),
            ".." => {
                normalized.pop();
            }
            _ => normalized.push(part),
        }
    }
    normalized
}

#[cfg(test)]
mod tests;
