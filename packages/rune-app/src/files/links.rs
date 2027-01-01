//! Resolve a file link relative to the document that displayed it, for both destinations.

use super::reader::Target;
use crate::{State, links::Kind, platform::workspace_open::LocalPathKeep};
use rune::Tx;
use rune_theme_codenomad::markdown::bare_paths::split_line_anchor;

pub(super) fn kind(s: &State, href: &str) -> Option<Kind> {
    if let Some(url) = crate::links::openable_http(href) {
        return Some(Kind::web(s, &url));
    }
    scoped_path(s.files.as_ref()?.reader.target()?, href)?;
    Some(if super::can_open_local_paths(s) {
        Kind::File
    } else {
        Kind::RemoteFile
    })
}

pub(super) fn open(s: &mut State, href: &str, external: bool, tx: &mut Tx) {
    let Some(ui) = s.files.as_ref() else { return };
    let Some(target) = ui.reader.target() else {
        return;
    };
    let href = href.trim();
    let Some(path) = scoped_path(target, href) else {
        crate::links::open_url(s, href, external, tx);
        return;
    };
    let directory = target.directory.clone();
    if !external {
        if let Some(ui) = &mut s.files {
            ui.open_reader_path_at(directory, path, split_line_anchor(href).1);
        }
    } else if super::can_open_local_paths(s) {
        let path = std::path::Path::new(&directory).join(path);
        (s.workspace_open.open_local_path_fn())(
            s,
            path.to_string_lossy().into_owned(),
            LocalPathKeep::None,
            None,
        );
    } else {
        let backend = ui.backend.clone();
        super::open_copy(s, &backend, directory, path);
    }
}

/// The scope-relative path a link names: relative to the document's directory
/// (Markdown semantics) and never outside the browsed directory.
fn scoped_path(target: &Target, href: &str) -> Option<String> {
    // A document outside the project links within its own drive or filesystem.
    if codenomad_client::files::host_path(&target.directory, &target.path) {
        let root_len = if crate::links::is_windows_drive(&target.path) {
            3
        } else {
            1
        };
        let root = target.path.get(..root_len)?;
        let parent = target.path.get(..target.path.rfind('/')?.max(root_len))?;
        return crate::links::resolve_scoped(href, parent, root)
            .map(|rest| format!("{root}{rest}"));
    }
    let document_directory = target
        .path
        .rsplit_once('/')
        .map(|(parent, _)| {
            format!(
                "{}/{}",
                target.directory.trim_end_matches(['/', '\\']),
                parent
            )
        })
        .unwrap_or_else(|| target.directory.clone());
    crate::links::resolve_scoped(href, &document_directory, &target.directory)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoped_paths_compose_document_directories_from_drive_and_unc_roots() {
        for (directory, path, href, want) in [
            (r"C:\", "docs/api.md", "./auth.md", Some("docs/auth.md")),
            (r"C:\", "api.md", "./auth.md", Some("auth.md")),
            (
                r"\\server\share\repo",
                "docs/api.md",
                "./auth.md",
                Some("docs/auth.md"),
            ),
            (r"\\server\share", "README.md", "./auth.md", Some("auth.md")),
            (
                "//server/share/repo",
                "docs/api.md",
                "../root.md#L2",
                Some("root.md"),
            ),
            ("/private", "docs/api.md", "./auth.md", Some("docs/auth.md")),
            (
                "/private",
                "docs/api.md",
                "file:///private/notes.md#L7",
                Some("notes.md"),
            ),
            ("/private", "docs/api.md", "file:///outside/notes.md", None),
            (
                "//server/share/repo",
                "docs/api.md",
                "../../escape.md",
                None,
            ),
        ] {
            let target = Target {
                session: "session".into(),
                directory: directory.into(),
                path: path.into(),
            };
            assert_eq!(
                scoped_path(&target, href).as_deref(),
                want,
                "{href} from {path} in {directory}"
            );
        }
    }
}
