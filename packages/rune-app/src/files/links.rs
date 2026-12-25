//! Link dispatch for rendered Markdown in the central reader, aligned with the
//! transcript's model: gestures classify first, then the destination decides
//! between an in-reader open and a validated external open.

use super::{Ui, reader::Target};
use rune::Tx;
use rune_theme_codenomad::markdown::{LinkClick, bare_paths::split_line_anchor, link_click};

/// Dispatches one activation of a rendered-document link.
pub(super) fn open(ui: &mut Ui, href: &str, tx: &mut Tx) {
    match link_click(tx) {
        // Shift/Alt and non-primary buttons never activate a reader link.
        LinkClick::Other => {}
        // Middle and Ctrl/Cmd clicks open outside the app, like the transcript:
        // validated external URLs, or backend-resolved URLs for relative links
        // that stay in the browsed scope. Everything else does nothing.
        LinkClick::External => {
            if !crate::links::open_external(href, tx)
                && let Some(target) = ui.reader.target()
                && scoped_path(target, href).is_some()
                && let Some(url) = ui.backend.file_link(href)
            {
                let _ = tx.open_url(&url);
            }
        }
        LinkClick::Plain => plain(ui, href, tx),
    }
}

/// A plain click navigates inside the reader while the destination stays in the
/// browsed scope, opens validated external URLs, and ignores everything else.
fn plain(ui: &mut Ui, href: &str, tx: &mut Tx) {
    let Some(target) = ui.reader.target() else {
        return;
    };
    let href = href.trim();
    // A same-document anchor names the current page; the reader has no anchor scrolling.
    if href.split('#').next().is_none_or(str::is_empty) {
        return;
    }
    // `file:` URLs name host paths outside the browsing-scope contract; never open them.
    if href
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file:"))
    {
        return;
    }
    let (directory, path, (_, line_target)) = (
        target.directory.clone(),
        scoped_path(target, href),
        split_line_anchor(href),
    );
    match path {
        Some(path) => {
            ui.open_reader_path_at(directory, path, line_target);
        }
        // Relative or out-of-scope paths that resolve to no workspace file stay put.
        None => {
            crate::links::open_external(href, tx);
        }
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
