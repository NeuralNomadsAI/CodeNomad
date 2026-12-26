use crate::{
    State, files, git,
    links::{
        decode, is_windows_drive, local_file_url_path, non_file, resolve, trim_trailing_slashes,
    },
    platform::workspace_open::{self, LocalPathKeep},
};
use rune_theme_codenomad::markdown::bare_paths::split_line_anchor;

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
        // This computer holds no such path: the reader asks the tab's server, whatever the click.
        let path = worktree_path.or_else(|| {
            let (_, native, host) = scope.as_ref()?;
            local_link_path(href, Some((native.as_str(), host.as_str())))
        });
        if scope.zip(path).is_some_and(|((backend, _, host), path)| {
            files::open_session_path_at(s, &backend, host, path, line_target)
        }) {
            return true;
        }
        let names_file = project_link_path(href).is_some()
            || href
                .trim()
                .get(..5)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file:"));
        if names_file {
            files::notify_open_failure(s, href.trim());
        }
        return names_file;
    };
    let is_file_url = local_file_url_path(href).is_some();
    let video = codenomad_client::files::video_mime(&local_path).is_some();
    let fallback = (!external && (!is_file_url || video))
        .then(|| {
            let (backend, _, host) = scope?;
            let path = worktree_path.or_else(|| video.then(|| local_path.clone()))?;
            let can_preview = files::can_preview_backend(s, &backend);
            can_preview.then_some((backend, host, path, line_target))
        })
        .flatten();
    let keep = match &fallback {
        None => LocalPathKeep::None,
        Some((_, _, path, _)) if video || is_preview_image(path) => LocalPathKeep::Files,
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
        let suffix = if local_file_url_path(href).is_some()
            && codenomad_client::files::video_mime(&local).is_none()
        {
            t("markdown.link.systemOpens")
        } else {
            t("markdown.link.pathOpens")
        };
        return Some(format!("{}\n{suffix}", display_path(&local)));
    }
    let (native, host) = scope?;
    let path = local_link_path(href, scope)?;
    let opens = t("markdown.link.fileOpens");
    Some(if path_in_scope(native, host, href).is_some() {
        opens.into()
    } else {
        format!("{}\n{opens}", display_path(&path))
    })
}

#[cfg(test)]
mod tests;
