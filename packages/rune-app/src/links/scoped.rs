//! Scope-confined href resolution for local checkout paths: Markdown-relative
//! links and `file:` URLs decode to paths that must stay inside a browsed
//! scope, with `..` clamping at the filesystem root, drive, or UNC share.

use rune_theme_codenomad::markdown::bare_paths::split_line_anchor;
use std::borrow::Cow;

/// The href as a path relative to the absolute `base`, when the destination stays
/// lexically inside `base`: `file:` URLs decode to a host path, absolute paths must
/// share the base's root, and scheme-like hrefs (`http:`, `javascript:`, …) are rejected.
pub(crate) fn resolve(href: &str, base: &str) -> Option<String> {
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

/// The absolute host path a `file:` URL names, when it is well-formed and rooted.
pub(crate) fn local_file_url_path(href: &str) -> Option<String> {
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

/// Whether the path starts with a Windows drive letter and separator.
pub(crate) fn is_windows_drive(path: &str) -> bool {
    matches!(
        path.as_bytes(),
        [letter, b':', b'/' | b'\\', ..] if letter.is_ascii_alphabetic()
    )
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

/// Whether the path names something other than a file under a local root: a
/// UNC prefix, a control character, or a scheme-like prefix.
pub(crate) fn non_file(path: &str) -> bool {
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

/// The path percent-decoded when every escape is well-formed, otherwise as written.
pub(crate) fn decode(path: &str) -> Cow<'_, str> {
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

/// The path with backslashes normalized to slashes and trailing slashes removed.
pub(crate) fn trim_trailing_slashes(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    let mut trimmed = normalized.as_str();
    while trimmed.ends_with('/') {
        trimmed = &trimmed[..trimmed.len() - 1];
    }
    trimmed.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_markdown_links_resolve_inside_the_exact_native_checkout() {
        for (href, base, want) in [
            (
                "./src/notes%20a.md#details",
                "/work/linked",
                Some("src/notes a.md"),
            ),
            ("src/%F0%9F%A6%80.md", "/work/linked", Some("src/🦀.md")),
            ("src/100%.md", "/work/linked", Some("src/100%.md")),
            (
                "docs/2026-11-26-算法工作台MVP-design.md#L10-L20",
                "/work/linked",
                Some("docs/2026-11-26-算法工作台MVP-design.md"),
            ),
            (
                "docs/résumé-été.md#L1-L5",
                "/work/linked",
                Some("docs/résumé-été.md"),
            ),
            (
                "docs/caf%C3%A9%20%E7%AE%97%E6%B3%95.md#L10-L20",
                "/work/linked",
                Some("docs/café 算法.md"),
            ),
            (
                "d:/Work/LINKED/Notes.md",
                "D:\\work\\linked",
                Some("Notes.md"),
            ),
            (
                "d:/Projets/été/工作/docs/café.md#L10-L20",
                "D:\\Projets\\Été\\工作",
                Some("docs/café.md"),
            ),
            (
                "C%3A/work/linked/docs/r%C3%A9sum%C3%A9.md#L4",
                "C:\\work\\linked",
                Some("docs/résumé.md"),
            ),
            ("file:///work/linked/src/a", "/work/linked", Some("src/a")),
            (
                "file:///work/linked/docs/caf%C3%A9%20%E7%AE%97%E6%B3%95.md#L10-L20",
                "/work/linked",
                Some("docs/café 算法.md"),
            ),
            (
                "file://localhost/work/linked/docs/%E7%AE%97%E6%B3%95.md?view=%2F#L10-L20",
                "/work/linked",
                Some("docs/算法.md"),
            ),
            (
                "file:/work/linked/docs/résumé.md#L2",
                "/work/linked",
                Some("docs/résumé.md"),
            ),
            (
                "file:///D:/work/linked/docs/r%C3%A9sum%C3%A9.md#L10-L20",
                "D:\\work\\linked",
                Some("docs/résumé.md"),
            ),
            (
                "file:D:\\work\\linked\\docs\\notes.md#L1",
                "D:\\work\\linked",
                Some("docs/notes.md"),
            ),
            (
                "file://D:/work/linked/docs/notes.md",
                "D:\\work\\linked",
                Some("docs/notes.md"),
            ),
            ("/work/Linked/src/a", "/work/linked", None),
            ("/work/linked-other/src/a", "/work/linked", None),
            ("../root/src/a", "/work/linked", None),
            ("%2e%2e/root/src/a", "/work/linked", None),
            ("//server/share/a", "/work/linked", None),
            ("%2F%2Fserver/share/a", "/work/linked", None),
            (
                "/%5Cfixture.invalid%5Cshare%5Cnotes.txt",
                "/work/linked",
                None,
            ),
            ("https://example.org/x", "/work/linked", None),
            ("javascript:alert(1)", "/work/linked", None),
            ("javascript%3Aalert(1)", "/work/linked", None),
            ("data:text/plain,x", "/work/linked", None),
            ("data%3Atext/plain,x", "/work/linked", None),
            ("foo%00bar", "/work/linked", None),
            ("file:///etc/passwd", "/work/linked", None),
            ("file:///work/linked-other/src/a", "/work/linked", None),
            ("file:///work/linked/../outside.md", "/work/linked", None),
            (
                "file:///work/linked/%2e%2e/outside.md",
                "/work/linked",
                None,
            ),
            (
                "file://server/share/work/linked/src/a",
                "/work/linked",
                None,
            ),
            ("file:////server/share/a", "/work/linked", None),
            ("file:///\\\\server\\share\\a", "/work/linked", None),
            ("file:///%5C%5Cserver%5Cshare", "/work/linked", None),
            ("file:///work/linked/src%2Fa", "/work/linked", None),
            ("file:///work/linked/src%5Ca", "/work/linked", None),
            ("file:///work/linked/foo%00bar", "/work/linked", None),
            ("file:///work/linked/100%.md", "/work/linked", None),
            ("file:///work/linked", "/work/linked", None),
            ("%66ile%3A%2F%2F%2Fwork/linked/src/a", "/work/linked", None),
            ("#current", "/work/linked", None),
            ("/work/linked", "/work/linked", None),
        ] {
            assert_eq!(resolve(href, base).as_deref(), want, "{href}");
        }
    }

    #[test]
    fn scoped_resolution_treats_unc_shares_and_drive_roots_as_containment_roots() {
        for (href, base, scope, want) in [
            // A UNC share is the containment root; relative links resolve below it.
            (
                "./auth.md",
                "//server/share/repo/docs",
                "//server/share/repo",
                Some("docs/auth.md"),
            ),
            (
                "../root.md#L2",
                "//server/share/repo/docs",
                "//server/share/repo",
                Some("root.md"),
            ),
            (
                r".\notes\a.md",
                r"\\server\share\repo",
                r"\\server\share\repo",
                Some("notes/a.md"),
            ),
            // `..` clamps at the share, like a drive or POSIX root.
            (
                "../../../outside.md",
                "//server/share/repo/docs",
                "//server/share",
                Some("outside.md"),
            ),
            // The share itself scopes like a drive root.
            ("./a.md", "//server/share", "//server/share", Some("a.md")),
            ("./a.md", "//server/share", "//server/share/", Some("a.md")),
            (
                "./a.md",
                r"\\server\share\",
                r"\\server\share",
                Some("a.md"),
            ),
            // A drive root scopes the whole drive.
            ("./a.md", "C:/docs", "C:/", Some("docs/a.md")),
            ("../../x.md", r"C:\docs", r"C:\", Some("x.md")),
            // Windows roots match case-insensitively; POSIX roots stay case-sensitive.
            (
                "./AUTH.md",
                "//Server/Share/repo/Docs",
                "//SERVER/SHARE/repo",
                Some("Docs/AUTH.md"),
            ),
            ("../root.md", "/work/Linked/docs", "/work/linked", None),
            (
                "../root.md",
                "/work/linked/docs",
                "/work/linked",
                Some("root.md"),
            ),
            // Escapes, foreign roots and scheme-like hrefs stay refused.
            (
                "../../escape.md",
                "//server/share/repo/docs",
                "//server/share/repo",
                None,
            ),
            (
                "//server/share/a.md",
                "//server/share/repo",
                "//server/share",
                None,
            ),
            (
                "//other/share/a.md",
                "//server/share/repo",
                "//server/share",
                None,
            ),
            (
                r"\\server\share\repo\a.md",
                "//server/share/repo",
                "//server/share",
                None,
            ),
            (
                "%2F%2Fother/share/a.md",
                "//server/share/repo",
                "//server/share",
                None,
            ),
            (
                "d:/x/a.md",
                "//server/share/repo/docs",
                "//server/share/repo",
                None,
            ),
            ("/etc/passwd", "//server/share/repo", "//server/share", None),
            (
                "file:///server/share/repo/a.md",
                "//server/share/repo",
                "//server/share",
                None,
            ),
            (
                "https://example.org/x",
                "//server/share/repo",
                "//server/share",
                None,
            ),
            (
                "javascript:alert(1)",
                "//server/share/repo",
                "//server/share",
                None,
            ),
            (
                "data:text/plain,x",
                "//server/share/repo",
                "//server/share",
                None,
            ),
            // Malformed or mismatched roots fail closed.
            ("./a.md", "//server/share/repo", "//server", None),
            ("./a.md", "//server/share/repo", "//", None),
            ("./a.md", "//server/", "//server/share", None),
            ("./a.md", "///share", "//server/share", None),
            ("./a.md", "//server/share/repo", "/work/linked", None),
            ("./a.md", "/work/linked", "//server/share/repo", None),
            ("./a.md", "//server/share/repo", "C:/", None),
        ] {
            assert_eq!(
                resolve_scoped(href, base, scope).as_deref(),
                want,
                "{href} against {base} in {scope}"
            );
        }
    }
}
