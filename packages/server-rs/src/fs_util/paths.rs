//! Lexical admission and canonicalization of client- and native-supplied paths, applied before
//! any filesystem call. [`local_absolute`] and [`under`] stay strictly local-drive-only on Windows
//! unless confined under an existing UNC root, so endpoints cannot accidentally initiate SMB/NTLM
//! traffic. Explicit workspace entrypoints use [`workspace_absolute`] / [`resolve_workspace_dir`],
//! and workspace-scoped operations use [`admits_for`] / [`canonical_for`] anchored to an opened
//! workspace's `(server, share)`.
//!
//! On Windows, `std::fs::canonicalize` / `GetFinalPathNameByHandleW` resolves mapped network
//! drives (`Q:\…`) and UNC shares to `\\?\UNC\server\share\…`, which `dunce` leaves verbatim.
//! [`simplify`] and [`canonicalize`] normalize safe verbatim UNC paths to `\\server\share\…`.
use std::{
    borrow::Cow,
    io,
    path::{Component, Path, PathBuf},
};

#[cfg(windows)]
fn utf16_len(s: &str) -> usize {
    if s.is_ascii() { s.len() } else { s.encode_utf16().count() }
}

#[cfg(windows)]
fn valid_unc_segment(seg: &str, allow_spaces: bool) -> bool {
    !seg.is_empty()
        && utf16_len(seg) <= 255
        && seg != "."
        && seg != ".."
        && !seg.starts_with(' ')
        && !seg.ends_with(['.', ' '])
        && !seg.bytes().any(|b| {
            b < 0x20
                || matches!(b, b'<' | b'>' | b':' | b'"' | b'/' | b'\\' | b'|' | b'?' | b'*')
                || (!allow_spaces && b.is_ascii_whitespace())
        })
        && !is_windows_device(seg)
}

#[cfg(windows)]
fn safe_normal_component(seg: &str) -> bool {
    !seg.is_empty()
        && utf16_len(seg) <= 255
        && !seg.ends_with(['.', ' '])
        && !seg.bytes().any(|b| b < 0x20 || matches!(b, b'<' | b'>' | b':' | b'"' | b'/' | b'\\' | b'|' | b'?' | b'*'))
        && !is_windows_device(seg)
}

/// Simplifies a Windows verbatim path (`\\?\C:\…` via `dunce`, and safe `\\?\UNC\server\share\…`
/// to `\\server\share\…`) without allocating when no rewrite is needed.
pub fn simplify(path: &Path) -> Cow<'_, Path> {
    #[cfg(not(windows))]
    {
        Cow::Borrowed(path)
    }
    #[cfg(windows)]
    {
        use std::path::Prefix;

        let simplified = dunce::simplified(path);
        let mut components = simplified.components();
        let Some(Component::Prefix(prefix)) = components.next() else {
            return Cow::Borrowed(simplified);
        };
        let Prefix::VerbatimUNC(server, share) = prefix.kind() else {
            return Cow::Borrowed(simplified);
        };
        let (Some(server), Some(share)) = (server.to_str(), share.to_str()) else {
            return Cow::Borrowed(simplified);
        };
        if !valid_unc_segment(server, false) || !valid_unc_segment(share, true) {
            return Cow::Borrowed(simplified);
        }
        let mut out = String::with_capacity(simplified.as_os_str().len());
        out.push_str("\\\\");
        out.push_str(server);
        out.push('\\');
        out.push_str(share);
        let mut has_tail = false;
        for component in components {
            match component {
                Component::RootDir => {}
                Component::Normal(name) => {
                    let Some(name) = name.to_str() else {
                        return Cow::Borrowed(simplified);
                    };
                    if !safe_normal_component(name) {
                        return Cow::Borrowed(simplified);
                    }
                    out.push('\\');
                    out.push_str(name);
                    has_tail = true;
                }
                _ => return Cow::Borrowed(simplified),
            }
        }
        if !has_tail {
            out.push('\\');
        }
        if utf16_len(&out) >= 260 {
            return Cow::Borrowed(simplified);
        }
        Cow::Owned(PathBuf::from(out))
    }
}

/// Normalizes a Git-emitted path on Windows where Git for Windows formats UNC shares with
/// forward slashes (`//server/share/…` -> `\\server\share\…`). Only rewrites valid UNC share
/// paths; malformed, device, verbatim and non-Windows paths are returned unchanged.
pub fn normalize_git_output(text: &str) -> Cow<'_, str> {
    #[cfg(windows)]
    if let Some(rest) = text.strip_prefix("//")
        && !rest.starts_with('/')
    {
        let mut candidate = String::with_capacity(2 + rest.len());
        candidate.push_str("\\\\");
        for (i, part) in rest.split('/').enumerate() {
            if i > 0 {
                candidate.push('\\');
            }
            candidate.push_str(part);
        }
        if unc_share_absolute(&candidate) {
            return Cow::Owned(candidate);
        }
    }
    Cow::Borrowed(text)
}

/// Canonicalizes `path` and simplifies both Windows verbatim drive paths (`\\?\C:\…`) and safe
/// verbatim UNC share paths (`\\?\UNC\server\share\…` -> `\\server\share\…`).
pub fn canonicalize(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    std::fs::canonicalize(path).map(|p| simplify(&p).into_owned())
}

/// Checks whether `text` begins with a valid Windows UNC share prefix (`\\server\share`)
/// without device/verbatim prefixes, NUL, or alternate data streams.
#[cfg(windows)]
pub(crate) fn valid_unc_prefix(text: &str) -> bool {
    use std::path::Prefix;

    if text.len() < 5 || text.len() > 32_768 || text.contains('\0') {
        return false;
    }
    if !text.starts_with("\\\\") || text.as_bytes().get(2) == Some(&b'\\') || text[2..].contains(':') {
        return false;
    }
    let Some(Component::Prefix(prefix)) = Path::new(text).components().next() else {
        return false;
    };
    let Prefix::UNC(server, share) = prefix.kind() else {
        return false;
    };
    let (Some(server), Some(share)) = (server.to_str(), share.to_str()) else {
        return false;
    };
    valid_unc_segment(server, false) && valid_unc_segment(share, true)
}

/// A valid Windows UNC share path (`\\server\share` or `\\server\share\…`), excluding device
/// namespaces (`\\.\…`), verbatim prefixes (`\\?\…`), `\??\…`, forward-slash forms (`//…`),
/// `..`, NUL, ADS (`:`) and reserved DOS device names. Always `false` on non-Windows.
pub fn unc_share_absolute(text: &str) -> bool {
    #[cfg(not(windows))]
    {
        let _ = text;
        false
    }
    #[cfg(windows)]
    {
        if !valid_unc_prefix(text) {
            return false;
        }
        Path::new(text).components().skip(1).all(|c| match c {
            Component::ParentDir => false,
            Component::Normal(name) => !is_windows_device(&name.to_string_lossy()),
            _ => true,
        })
    }
}

/// Returns `true` if `a` and `b` are both Windows UNC share paths on the exact same
/// `(server, share)` (case-insensitive). Always `false` on non-Windows.
pub fn same_unc_share(a: &Path, b: &Path) -> bool {
    #[cfg(not(windows))]
    {
        let _ = (a, b);
        false
    }
    #[cfg(windows)]
    {
        use std::path::Prefix;
        let (Some(Component::Prefix(pa)), Some(Component::Prefix(pb))) = (a.components().next(), b.components().next())
        else {
            return false;
        };
        match (pa.kind(), pb.kind()) {
            (Prefix::UNC(sa, sha), Prefix::UNC(sb, shb)) => {
                same_os_ignore_case(sa, sb) && same_os_ignore_case(sha, shb)
            }
            _ => false,
        }
    }
}

/// An absolute path on a local drive (Windows `X:\…`, never UNC) or under `/` (POSIX),
/// without `..`, NUL, alternate data streams or Windows device names.
pub fn local_absolute(text: &str) -> bool {
    if text.is_empty() || text.len() > 32_768 || text.contains('\0') {
        return false;
    }
    #[cfg(windows)]
    {
        let b = text.as_bytes();
        let separator = |c: u8| c == b'\\' || c == b'/';
        // Only `X:\` or `X:/`: refuses `\\host\share`, `//host`, `\\?\`, `\\.\`,
        // `\??\`, `UNC\…`, root-relative `\x` and drive-relative `X:x`.
        if (b.len() < 3 || !b[0].is_ascii_alphabetic() || b[1] != b':' || !separator(b[2])) || text[2..].contains(':') {
            return false;
        }
    }
    #[cfg(not(windows))]
    if !text.starts_with('/') {
        return false;
    }
    Path::new(text).components().all(|c| match c {
        Component::ParentDir => false,
        #[cfg(windows)]
        Component::Normal(name) => !is_windows_device(&name.to_string_lossy()),
        _ => true,
    })
}

/// Explicit admission for user-chosen workspace/browser folders: [`local_absolute`] or a valid
/// Windows UNC share ([`unc_share_absolute`]). Never use on unanchored endpoints.
pub fn workspace_absolute(text: &str) -> bool {
    local_absolute(text) || unc_share_absolute(text)
}

/// `CON`, `NUL`, `COM1`… open a device whatever their directory or extension.
#[cfg(windows)]
pub(crate) fn is_windows_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end_matches(' ');
    if !(3..=7).contains(&stem.len()) {
        return false;
    }
    if stem.eq_ignore_ascii_case("CON")
        || stem.eq_ignore_ascii_case("PRN")
        || stem.eq_ignore_ascii_case("AUX")
        || stem.eq_ignore_ascii_case("NUL")
        || stem.eq_ignore_ascii_case("CONIN$")
        || stem.eq_ignore_ascii_case("CONOUT$")
    {
        return true;
    }
    if let Some((prefix, rest)) = stem.split_at_checked(3)
        && (prefix.eq_ignore_ascii_case("COM") || prefix.eq_ignore_ascii_case("LPT"))
    {
        return matches!(rest, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³");
    }
    false
}

#[cfg(windows)]
fn same_os_ignore_case(x: &std::ffi::OsStr, y: &std::ffi::OsStr) -> bool {
    if x == y {
        return true;
    }
    if let (Some(xs), Some(ys)) = (x.to_str(), y.to_str())
        && xs.is_ascii()
        && ys.is_ascii()
    {
        return xs.eq_ignore_ascii_case(ys);
    }
    x.to_string_lossy().to_lowercase() == y.to_string_lossy().to_lowercase()
}

pub(crate) fn same_component(a: Component<'_>, b: Component<'_>) -> bool {
    same(a, b)
}

fn same(a: Component, b: Component) -> bool {
    #[cfg(windows)]
    {
        if a == b {
            return true;
        }
        use std::path::Prefix;
        if let (Component::Prefix(pa), Component::Prefix(pb)) = (a, b)
            && let (Prefix::UNC(sa, sha), Prefix::UNC(sb, shb)) = (pa.kind(), pb.kind())
        {
            return same_os_ignore_case(sa, sb) && same_os_ignore_case(sha, shb);
        }
        same_os_ignore_case(a.as_os_str(), b.as_os_str())
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

/// `path` is lexically equal to or below `root` (case-insensitive on Windows; separators and
/// repeated separators ignored).
///
/// An empty `root` (`--unrestricted-root`) admits **only** [`local_absolute`] paths (refusing all
/// UNC shares). A non-empty UNC `root` admits only valid UNC paths lexically under `root`.
pub fn under(root: &Path, path: &Path) -> bool {
    let Some(text) = path.to_str() else { return false };
    let root_is_unc = root.to_str().is_some_and(unc_share_absolute);
    if root_is_unc {
        if !unc_share_absolute(text) {
            return false;
        }
    } else if !local_absolute(text) {
        return false;
    }
    let mut parts = path.components();
    root.components().all(|r| parts.next().is_some_and(|p| same(r, p)))
}

/// Workspace-anchored pre-I/O admission (replaces `local_absolute` on workspace-scoped paths).
/// Local drive / POSIX paths behave identically to [`local_absolute`]; Windows UNC paths are
/// admitted **only** when `candidate` shares `anchor`'s `(server, share)` AND (`scope` is empty
/// or [`under(scope, candidate)`]).
pub fn admits_for(scope: &Path, anchor: &Path, candidate: &str) -> bool {
    if local_absolute(candidate) {
        return true;
    }
    #[cfg(windows)]
    if unc_share_absolute(candidate) {
        let p = Path::new(candidate);
        return same_unc_share(anchor, p) && (scope.as_os_str().is_empty() || under(scope, p));
    }
    #[cfg(not(windows))]
    let _ = (scope, anchor);
    false
}

/// Like [`admits_for`], also enforcing lexical [`under(scope, candidate)`] whenever `scope` is a
/// non-empty local/POSIX root (replaces `under(&app.scope, ...)` on workspace-scoped paths while
/// allowing mapped-drive aliases `Q:\…` when `scope` is a Windows UNC share).
pub fn admits_scoped_for(scope: &Path, anchor: &Path, candidate: &str) -> bool {
    if !admits_for(scope, anchor, candidate) {
        return false;
    }
    if !scope.as_os_str().is_empty() && !scope.to_str().is_some_and(unc_share_absolute) {
        return under(scope, Path::new(candidate));
    }
    true
}

/// Multi-workspace variant of [`admits_for`]: admits a UNC path only when at least one opened
/// workspace in `anchors` shares its `(server, share)` and `scope` permits it.
pub fn admits_for_any(scope: &Path, anchors: &[&Path], candidate: &str) -> bool {
    if local_absolute(candidate) {
        return true;
    }
    #[cfg(windows)]
    if unc_share_absolute(candidate) {
        let p = Path::new(candidate);
        return anchors.iter().any(|a| same_unc_share(a, p)) && (scope.as_os_str().is_empty() || under(scope, p));
    }
    #[cfg(not(windows))]
    let _ = (scope, anchors);
    false
}

/// Post-canonicalization confinement check: verifies `real` stays within `scope` (requiring
/// [`under(scope, real)`] when `scope` is non-empty, or [`workspace_absolute`] when `scope` is
/// empty) and, on Windows, shares `anchor`'s `(server, share)` whenever `real` is a UNC path.
pub fn admits_canonical(scope: &Path, anchor: &Path, real: &Path) -> bool {
    let Some(real_str) = real.to_str() else { return false };
    let in_scope = if scope.as_os_str().is_empty() { workspace_absolute(real_str) } else { under(scope, real) };
    if !in_scope {
        return false;
    }
    #[cfg(windows)]
    if unc_share_absolute(real_str) && !same_unc_share(anchor, real) {
        return false;
    }
    #[cfg(not(windows))]
    let _ = anchor;
    true
}

/// Canonicalizes `path` only after verifying [`admits_scoped_for(scope, anchor, path)`], then
/// confirms the resolved target satisfies [`admits_canonical(scope, anchor, &real)`].
pub fn canonical_for(scope: &Path, anchor: &Path, path: impl AsRef<Path>) -> Option<PathBuf> {
    let path = path.as_ref();
    if !admits_scoped_for(scope, anchor, path.to_str()?) {
        return None;
    }
    let real = canonicalize(path).ok()?;
    admits_canonical(scope, anchor, &real).then_some(real)
}

/// Whether `raw` names the opened folder `root` itself, under any spelling.
pub async fn names_folder(scope: &Path, root: &Path, raw: &str) -> bool {
    let (scope, root, raw) = (scope.to_owned(), root.to_owned(), raw.to_owned());
    tokio::task::spawn_blocking(move || canonical_for(&scope, &root, &raw).as_deref() == Some(root.as_path()))
        .await
        .unwrap_or(false)
}

/// The physical path of a lexically admitted `path`; `None` without any
/// filesystem access when `path` is not admitted under `root`.
pub fn canonical(root: &Path, path: impl AsRef<Path>) -> Option<PathBuf> {
    let path = path.as_ref();
    if !under(root, path) { None } else { canonicalize(path).ok() }
}

/// Resolves a [`local_absolute`] `path` to its canonical physical location, or to the
/// canonical nearest existing directory ancestor joined with its remaining missing normal
/// components, then verifies confinement under `root`.
///
/// Refuses non-local/UNC/device/`..`/NUL/ADS paths without any filesystem call,
/// dangling symlinks, non-directory ancestors, and any target that resolves outside `root`.
pub fn resolve_under(root: &Path, path: impl AsRef<Path>) -> Option<PathBuf> {
    let resolved = canonical_or_ancestor(path.as_ref())?;
    under(root, &resolved).then_some(resolved)
}

/// Resolves an explicit user-chosen workspace directory (`POST /api/workspaces`) under `scope`.
/// Admits local drives, mapped network drives (`Q:\…` -> `\\server\share\…`), and valid UNC
/// shares when `scope` is empty or lexically encloses the UNC share; refuses out-of-scope UNC
/// shares before any filesystem call.
pub fn resolve_workspace_dir(scope: &Path, path: impl AsRef<Path>) -> Option<PathBuf> {
    let path = path.as_ref();
    let text = path.to_str()?;
    if !workspace_absolute(text) {
        return None;
    }
    if !scope.as_os_str().is_empty() && unc_share_absolute(text) && !under(scope, path) {
        return None;
    }
    let resolved = canonical_or_ancestor_inner(path)?;
    if scope.as_os_str().is_empty() {
        resolved.to_str().is_some_and(workspace_absolute).then_some(resolved)
    } else {
        under(scope, &resolved).then_some(resolved)
    }
}

/// Admits the input before I/O. Callers must check the resolved target's locality and scope.
pub(crate) fn canonical_or_ancestor(path: &Path) -> Option<PathBuf> {
    if !local_absolute(path.to_str()?) {
        return None;
    }
    canonical_or_ancestor_inner(path)
}

fn canonical_or_ancestor_inner(path: &Path) -> Option<PathBuf> {
    if let Ok(real) = canonicalize(path) {
        return Some(real);
    }
    let mut current = path.to_path_buf();
    let mut missing = Vec::new();
    loop {
        match std::fs::symlink_metadata(&current) {
            // An existing entry (e.g. a dangling symlink, symlink loop, or unreadable node)
            // failed `canonicalize`: never treat it as a missing suffix.
            Ok(_) => return None,
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => return None,
            Err(_) => {}
        }
        missing.push(current.file_name()?.to_owned());
        current = current.parent()?.to_path_buf();
        if let Ok(real) = canonicalize(&current) {
            if !real.is_dir() {
                return None;
            }
            let mut resolved = real;
            for part in missing.into_iter().rev() {
                resolved.push(part);
            }
            return Some(resolved);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(windows)]
    fn windows_refuses_network_device_and_relative_forms() {
        let root = Path::new(r"C:\Work\root");
        for p in [
            r"\\host\share\x",
            r"//host/share/x",
            r"\/host\share",
            r"/\host\share",
            r"\\?\C:\Work\root",
            r"\\?\UNC\host\share",
            r"\\.\pipe\probe",
            r"\??\C:\Work\root",
            r"UNC\host\share",
            r"\Work\root",
            r"C:Work\root",
            r"C:\Work\root\..\other",
            r"C:\Work\root\x:stream",
            r"C:\Work\root\NUL",
            r"C:\Work\root\com1.txt",
            r"C:\Work\rootx",
            r"C:\Work",
            r"D:\Work\root",
            "C:\\Work\\root\0",
            "",
        ] {
            assert!(!under(root, Path::new(p)), "{p}");
            assert!(canonical(root, p).is_none(), "{p}");
        }
        for p in [r"C:\Work\root", r"c:/work/ROOT/sub", r"C:\Work\root\\a\.\b\"] {
            assert!(under(root, Path::new(p)), "{p}");
        }
    }

    #[test]
    #[cfg(not(windows))]
    fn posix_requires_the_lexical_prefix() {
        let root = Path::new("/work/root");
        for p in ["work/root", "/work/root/../x", "/work/rootx", "/work", "//work/root/../a"] {
            assert!(!under(root, Path::new(p)), "{p}");
        }
        assert!(under(root, Path::new("/work//root/a")));
    }

    #[test]
    fn admitted_paths_still_resolve() {
        let dir = dunce::canonicalize(std::env::temp_dir()).unwrap();
        assert_eq!(canonical(&dir, &dir).as_deref(), Some(dir.as_path()));
        // Unrestricted: any local absolute path, never a network or relative one.
        let anywhere = Path::new("");
        assert!(under(anywhere, &dir) && !under(anywhere, Path::new("relative")));
        #[cfg(windows)]
        assert!(!under(anywhere, Path::new(r"\\host\share\x")) && !under(anywhere, Path::new(r"C:\a\..\b")));
    }

    fn make_dir_link(link: &Path, target: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link).unwrap();
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let out = std::process::Command::new("cmd")
                .creation_flags(0x0800_0000)
                .args(["/c", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .output()
                .unwrap();
            assert!(out.status.success(), "mklink /J failed: {}", String::from_utf8_lossy(&out.stderr));
        }
    }

    #[test]
    fn resolve_under_admits_alias_into_scope_and_rejects_escapes() {
        let base = dunce::canonicalize(crate::shared::test_dir("paths-resolve-under")).unwrap();
        let scope = base.join("private").join("root");
        let inside = scope.join("project");
        let outside = base.join("outside");
        let alias = base.join("var-alias");
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        make_dir_link(&alias, &scope);

        // Alias outside scope pointing to canonical scope (like macOS /var -> /private/var) is admitted.
        assert_eq!(resolve_under(&scope, alias.join("project")).as_deref(), Some(inside.as_path()));
        // Missing child under an aliased existing directory resolves under canonical scope.
        assert_eq!(
            resolve_under(&scope, alias.join("project").join("future").join("nested")),
            Some(inside.join("future").join("nested"))
        );

        // Symlink/junction inside scope pointing outside scope is refused, direct and with missing suffix.
        let escape = scope.join("escape-link");
        make_dir_link(&escape, &outside);
        assert_eq!(resolve_under(&scope, &escape), None);
        assert_eq!(resolve_under(&scope, escape.join("child")), None);

        // Regular file ancestor cannot host a missing child path.
        let file = inside.join("plain.txt");
        std::fs::write(&file, "data").unwrap();
        assert_eq!(resolve_under(&scope, file.join("child")), None);

        // Direct outside path and lexical parent traversal are refused.
        assert_eq!(resolve_under(&scope, &outside), None);
        assert_eq!(resolve_under(&scope, inside.join("..").join("..").join("outside")), None);

        // Dangling link inside scope is refused rather than treated as missing.
        #[cfg(unix)]
        {
            let dangling = scope.join("dangling");
            std::os::unix::fs::symlink(outside.join("absent"), &dangling).unwrap();
            assert_eq!(resolve_under(&scope, &dangling), None);
            assert_eq!(resolve_under(&scope, dangling.join("child")), None);
        }

        #[cfg(windows)]
        {
            let _ = std::fs::remove_dir(&escape);
            let _ = std::fs::remove_dir(&alias);
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    #[cfg(windows)]
    fn windows_unc_admission_stays_fail_closed_and_share_anchored() {
        let anywhere = Path::new("");
        let local_root = Path::new(r"C:\Work\root");
        let unc_root = Path::new(r"\\Truenas02\2026\project");
        let unc_sub = r"\\Truenas02\2026\project\sub";
        let unc_sibling = r"\\Truenas02\2026\other";
        let unc_other_share = r"\\Truenas02\2025\project";
        let unc_other_host = r"\\attacker\share\probe";

        // Local-only helpers keep refusing UNC paths even in unrestricted mode.
        assert!(!local_absolute(unc_sub));
        assert!(!under(anywhere, Path::new(unc_sub)));
        assert!(!under(local_root, Path::new(unc_sub)));
        assert_eq!(resolve_under(local_root, unc_other_host), None);
        assert_eq!(resolve_under(anywhere, unc_other_host), None);

        // Explicit workspace admission accepts valid UNC shares and rejects malformed/device forms.
        assert!(workspace_absolute(unc_sub));
        assert!(workspace_absolute(r"\\Truenas02\2026"));
        for bad in [
            r"//Truenas02/2026/project",
            r"\/Truenas02\2026",
            r"/\Truenas02\2026",
            r"\\?\UNC\Truenas02\2026",
            r"\\.\pipe\probe",
            r"\??\UNC\Truenas02\2026",
            r"\\Truenas02",
            r"\\Truenas02\",
            r"\\.\share\x",
            r"\\..\share\x",
            r"\\Truenas02\.\x",
            r"\\Truenas02\..\x",
            r"\\Truenas02\2026\..\other",
            r"\\Truenas02\2026\CON",
            r"\\Truenas02\2026\a:stream",
        ] {
            assert!(!unc_share_absolute(bad), "{bad}");
            assert!(!workspace_absolute(bad), "{bad}");
        }

        // `under` with a UNC root confines lexically to that UNC root.
        assert!(under(unc_root, Path::new(unc_sub)));
        assert!(under(unc_root, Path::new(r"\\truenas02\2026\PROJECT\sub")));
        assert!(!under(unc_root, Path::new(unc_sibling)));
        assert!(!under(unc_root, Path::new(unc_other_share)));
        assert!(!under(unc_root, Path::new(unc_other_host)));

        // `admits_for` / `admits_scoped_for` anchor UNC paths to the workspace share.
        assert!(admits_for(anywhere, unc_root, unc_sub));
        assert!(admits_for(anywhere, unc_root, unc_sibling));
        assert!(!admits_for(anywhere, unc_root, unc_other_share));
        assert!(!admits_for(anywhere, unc_root, unc_other_host));
        assert!(!admits_for(anywhere, local_root, unc_other_host));
        assert!(admits_for(unc_root, unc_root, unc_sub));
        assert!(!admits_for(unc_root, unc_root, unc_sibling));
        assert!(admits_scoped_for(unc_root, unc_root, r"Q:\project\sub"));
        assert!(!admits_scoped_for(local_root, local_root, r"D:\other"));
        assert!(!admits_canonical(unc_root, unc_root, Path::new(r"C:\outside\dir")));
        assert!(admits_canonical(unc_root, unc_root, Path::new(unc_sub)));
        assert!(!admits_canonical(unc_root, unc_root, Path::new(unc_sibling)));
        assert!(!admits_canonical(anywhere, local_root, Path::new(unc_sub)));

        // `resolve_workspace_dir` rejects out-of-scope UNC shares before any I/O.
        assert_eq!(resolve_workspace_dir(local_root, unc_other_host), None);
        assert_eq!(resolve_workspace_dir(unc_root, unc_other_host), None);
        assert_eq!(resolve_workspace_dir(unc_root, unc_sibling), None);

        // `simplify` strips verbatim `\\?\UNC\` safely and leaves long/reserved paths verbatim.
        assert_eq!(
            simplify(Path::new(r"\\?\UNC\Truenas02\2026\project")).as_ref(),
            Path::new(r"\\Truenas02\2026\project")
        );
        let long = format!(r"\\?\UNC\Truenas02\2026\{}", "a".repeat(250));
        assert_eq!(simplify(Path::new(&long)).as_ref(), Path::new(&long));
        let reserved = Path::new(r"\\?\UNC\Truenas02\2026\CON");
        assert_eq!(simplify(reserved).as_ref(), reserved);

        // `normalize_git_output` converts Git for Windows forward-slash UNC output only.
        assert_eq!(normalize_git_output("//Truenas02/2026/project").as_ref(), r"\\Truenas02\2026\project");
        assert_eq!(normalize_git_output("C:/Work/repo").as_ref(), "C:/Work/repo");
        assert_eq!(normalize_git_output("//host").as_ref(), "//host");
    }

    #[test]
    #[cfg(windows)]
    fn windows_device_and_unc_case_helpers_match_contract() {
        for dev in [
            "CON", "con", "CON.txt", "CON .txt", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$", "COM1", "com9", "COM¹",
            "COM²", "COM³", "LPT1", "lpt9", "LPT¹", "LPT²", "LPT³",
        ] {
            assert!(is_windows_device(dev), "expected device: {dev}");
        }
        for ok in ["COM0", "COM10", "LPT0", "CON1", "file.txt", ""] {
            assert!(!is_windows_device(ok), "expected non-device: {ok}");
        }
        assert!(same_unc_share(Path::new(r"\\Server\Share\a"), Path::new(r"\\server\SHARE\b")));
        assert!(same_unc_share(Path::new(r"\\Serveur-Été\Partage"), Path::new(r"\\serveur-été\partage")));
        assert!(!same_unc_share(Path::new(r"\\Server\Share\a"), Path::new(r"\\Server\Other\a")));
    }
}
