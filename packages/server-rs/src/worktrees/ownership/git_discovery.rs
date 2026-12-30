//! Host path resolution and Git common-directory / repository-root discovery.
use super::reject_network_path_against;
use std::path::{Path, PathBuf};
pub(super) fn head_cannot_name_repository(path: &Path) -> bool {
    use std::io::{ErrorKind, Read};
    match std::fs::symlink_metadata(path) {
        Err(error) => error.kind() == ErrorKind::NotFound,
        Ok(meta) if meta.is_dir() => true,
        // Keep links and ambiguous reads closed; Git resolves the external
        // target's actual common directory during the asynchronous admission.
        Ok(meta) if meta.is_file() && meta.len() <= 4096 => {
            let mut opts = std::fs::OpenOptions::new();
            opts.read(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.custom_flags(libc::O_NONBLOCK);
            }
            let Ok(file) = opts.open(path) else { return false };
            if !file.metadata().is_ok_and(|m| m.is_file() && m.len() <= 4096) {
                return false;
            }
            let mut head = Vec::new();
            file.take(4097).read_to_end(&mut head).is_ok()
                && head.len() <= 4096
                && !head.strip_prefix(b"ref:").is_some_and(|target| target.trim_ascii_start().starts_with(b"refs/"))
                && !head.get(..40).is_some_and(|oid| oid.iter().all(u8::is_ascii_hexdigit))
        }
        _ => false,
    }
}

/// `resolveDirectoryPath`: the real path, or the real nearest ancestor joined with the
/// missing components; `None` when an existing entry cannot be resolved.
pub fn resolve_directory(directory: &str) -> Option<PathBuf> {
    let trimmed = crate::shared::js_trim(directory);
    if trimmed.is_empty() {
        return None;
    }
    let raw = trimmed;
    let style = crate::fs_util::node_path::Style::host();
    let absolute = if style.is_absolute(raw) {
        style.normalize(raw)
    } else {
        style.join(&std::env::current_dir().ok()?.to_string_lossy(), raw)
    };
    let mut current = PathBuf::from(absolute);
    if crate::bench::isolated_opencode() {
        return crate::bench::checked_fixture_path(&current).ok().map(|path| path.into_owned());
    }
    let mut missing: Vec<std::ffi::OsString> = Vec::new();
    loop {
        match crate::fs_util::paths::canonicalize(&current) {
            Ok(real) => return Some(missing.iter().rev().fold(real, |p, c| p.join(c))),
            Err(_) => {
                if std::fs::symlink_metadata(&current).is_ok()
                    || std::fs::symlink_metadata(&current).err()?.kind() != std::io::ErrorKind::NotFound
                {
                    return None;
                }
                missing.push(current.file_name()?.to_owned());
                current = current.parent()?.to_path_buf();
            }
        }
    }
}
/// `isPathWithinWorktree` (host paths).
pub fn within(root: &Path, candidate: &Path) -> bool {
    let style = crate::fs_util::node_path::Style::host();
    let relative = style.relative(&root.to_string_lossy(), &candidate.to_string_lossy());
    relative.is_empty()
        || relative != ".."
            && !relative.starts_with(&format!("..{}", std::path::MAIN_SEPARATOR))
            && !style.is_absolute(&relative)
}
/// `readGitCommonDirectory`: the canonical Git common directory, `None` when unreadable.
pub async fn common_directory(dir: &Path) -> Option<PathBuf> {
    read_common_directory(dir).await.ok().flatten()
}

pub(super) async fn read_common_directory(dir: &Path) -> Result<Option<PathBuf>, ()> {
    let dir = crate::bench::checked_fixture_path(dir).map_err(|_| ())?;
    let dir = dir.as_ref();
    if let Ok(discovered) = strict_common_directory(dir).await {
        return Ok(discovered);
    }
    let out = crate::git_exec::CheckoutProbe::CommonDirectory.read(dir).await.map_err(|_| ())?;
    if out.not_a_repository() {
        return Ok(None);
    }
    let out = out.ok().map_err(|_| ())?;
    let trimmed = crate::fs_util::paths::normalize_git_output(out.text().trim()).into_owned();
    let anchor = dir.to_path_buf();
    tokio::task::spawn_blocking(move || {
        crate::fs_util::paths::admits_for(Path::new(""), &anchor, &trimmed)
            .then(|| {
                let path = crate::bench::checked_fixture_path(Path::new(&trimmed)).ok()?;
                crate::fs_util::paths::canonicalize(path)
                    .ok()
                    .filter(|real| crate::fs_util::paths::admits_canonical(Path::new(""), &anchor, real))
            })
            .flatten()
    })
    .await
    .map_err(|_| ())?
    .map(Some)
    .ok_or(())
}
pub(super) async fn shares_common_directory(left: &Path, right: &Path) -> Result<bool, ()> {
    let (a, b) = tokio::join!(read_common_directory(left), read_common_directory(right));
    let (a, b) = (a?, b?);
    #[cfg(all(test, any(unix, windows)))]
    if a.is_some() && a == b {
        crate::worktrees::fence_test_trace::after_shared_directory().await;
    }
    Ok(a.is_some() && a == b)
}

fn read_small_text(path: &Path) -> Result<String, ()> {
    use std::io::Read;
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NONBLOCK);
    }
    let file = opts.open(path).map_err(|_| ())?;
    let meta = file.metadata().map_err(|_| ())?;
    if !meta.is_file() || meta.len() > 64 * 1024 {
        return Err(());
    }
    let mut buf = Vec::new();
    file.take(64 * 1024 + 1).read_to_end(&mut buf).map_err(|_| ())?;
    if buf.len() > 64 * 1024 {
        return Err(());
    }
    String::from_utf8(buf).map_err(|_| ())
}

fn strip_eol(s: &str) -> &str {
    s.strip_suffix('\n').map_or(s, |r| r.strip_suffix('\r').unwrap_or(r))
}

/// Validates that a Git admin directory contains a structurally valid `HEAD`
/// (symlink to `refs/...`, `ref: refs/...`, or 40/64-hex OID).
pub(in crate::worktrees) fn valid_git_head(admin: &Path) -> bool {
    let head_path = admin.join("HEAD");
    let Ok(head_meta) = std::fs::symlink_metadata(&head_path) else {
        return false;
    };
    if head_meta.file_type().is_symlink() {
        std::fs::read_link(&head_path)
            .ok()
            .and_then(|target| target.to_str().map(|s| !s.contains('\\') && s.starts_with("refs/")))
            .unwrap_or(false)
    } else if head_meta.is_file() && head_meta.len() <= 4096 {
        let Ok(content) = read_small_text(&head_path) else {
            return false;
        };
        let content = strip_eol(&content);
        content.strip_prefix("ref:").is_some_and(|rest| rest.trim_start().starts_with("refs/"))
            || (matches!(content.len(), 40 | 64) && content.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
    } else {
        false
    }
}

/// Validates that a Git admin/common directory pair still contains `objects`, `refs`, and a
/// structurally valid `HEAD` (symlink to `refs/...`, `ref: refs/...`, or 40/64-hex OID).
pub(in crate::worktrees) fn valid_git_admin(admin: &Path, common: &Path) -> bool {
    std::fs::metadata(common.join("objects")).is_ok()
        && std::fs::metadata(common.join("refs")).is_ok()
        && valid_git_head(admin)
}

fn same_lexical_path(entry: &Path, canonical: &Path) -> bool {
    let mut left = entry.components();
    let mut right = canonical.components();
    loop {
        match (left.next(), right.next()) {
            (None, None) => return true,
            (Some(a), Some(b)) => {
                #[cfg(windows)]
                let equal =
                    a.as_os_str().to_str().zip(b.as_os_str().to_str()).is_some_and(|(x, y)| x.eq_ignore_ascii_case(y));
                #[cfg(not(windows))]
                let equal = a == b;
                if !equal {
                    return false;
                }
            }
            _ => return false,
        }
    }
}

fn is_plain_absolute(anchor: &Path, entry: &str, path: &Path) -> bool {
    if !path.is_absolute() || reject_network_path_against(Some(anchor), entry, path).is_err() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        matches!(
            path.components().next(),
            Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::UNC(..))
        )
    }
    #[cfg(not(windows))]
    {
        true
    }
}

fn is_verbatim_path(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        matches!(
            path.components().next(),
            Some(Component::Prefix(prefix))
                if matches!(
                    prefix.kind(),
                    Prefix::Verbatim(_) | Prefix::VerbatimDisk(_) | Prefix::VerbatimUNC(..)
                )
        )
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

pub(super) fn parse_ceiling_directories(target: &Path) -> Result<Vec<PathBuf>, ()> {
    let Some(raw) = std::env::var_os("GIT_CEILING_DIRECTORIES") else {
        return Ok(Vec::new());
    };
    if is_verbatim_path(target) {
        return Err(());
    }
    let text = raw.to_str().ok_or(())?;
    let sep = if cfg!(windows) { ';' } else { ':' };
    let mut ceilings = Vec::new();
    for entry in text.split(sep) {
        if entry.is_empty() {
            return Err(());
        }
        let path = Path::new(entry);
        if !is_plain_absolute(target, entry, path) {
            return Err(());
        }
        if path.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
            return Err(());
        }
        let canonical = crate::fs_util::paths::canonicalize(path).map_err(|_| ())?;
        if is_verbatim_path(&canonical) || !same_lexical_path(path, &canonical) {
            return Err(());
        }
        ceilings.push(canonical);
    }
    Ok(ceilings)
}

pub(in crate::worktrees) struct StrictCheckout {
    pub root: PathBuf,
    pub admin: PathBuf,
    pub common: PathBuf,
}

/// Filesystem-only strict Git discovery mirroring TS `discoverCheckoutCommonDirectory`.
/// Returns `Ok(Some(layout))` for a validated Git checkout, `Ok(None)` when absence of a
/// checkout is verified, and `Err(())` on any ambiguous layout (incomplete `.git`,
/// bare/separate markers, or Git env overrides).
pub(in crate::worktrees) fn strict_discover_checkout(dir: &Path) -> Result<Option<StrictCheckout>, ()> {
    use std::io::ErrorKind;
    let dir = crate::bench::checked_fixture_path(dir).map_err(|_| ())?;
    const DISCOVERY_ENV: &[&str] = &[
        "GIT_DIR",
        "GIT_COMMON_DIR",
        "GIT_WORK_TREE",
        "GIT_IMPLICIT_WORK_TREE",
        "GIT_DISCOVERY_ACROSS_FILESYSTEM",
        "GIT_OBJECT_DIRECTORY",
    ];
    if DISCOVERY_ENV.iter().any(|key| std::env::var_os(key).is_some()) {
        return Err(());
    }
    let read_small = read_small_text;
    let mut current = crate::fs_util::paths::canonicalize(dir).map_err(|_| ())?;
    let info = std::fs::metadata(&current).map_err(|_| ())?;
    if !info.is_dir() {
        return Err(());
    }
    #[cfg(unix)]
    let device = {
        use std::os::unix::fs::MetadataExt;
        info.dev()
    };
    let mut ceilings: Option<Vec<PathBuf>> = None;
    let root = loop {
        if current.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(".git")) {
            return Err(());
        }
        match std::fs::symlink_metadata(current.join(".git")) {
            Ok(_) => break current,
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(_) => return Err(()),
        }
        for entry in ["HEAD", "commondir"] {
            match std::fs::symlink_metadata(current.join(entry)) {
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                _ => return Err(()),
            }
        }
        let Some(parent) = current.parent() else { return Ok(None) };
        if parent == current {
            return Ok(None);
        }
        // GIT_CEILING_DIRECTORIES only stops upward traversal into a strict ancestor.
        let active_ceilings = match ceilings.as_ref() {
            Some(list) => list,
            None => ceilings.insert(parse_ceiling_directories(&current)?),
        };
        if active_ceilings.iter().any(|ceiling| ceiling == parent) {
            return Ok(None);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if std::fs::metadata(parent).map_err(|_| ())?.dev() != device {
                return Ok(None);
            }
        }
        current = parent.to_path_buf();
    };
    let entry = root.join(".git");
    let entry_meta = std::fs::symlink_metadata(&entry).map_err(|_| ())?;
    if entry_meta.file_type().is_symlink() {
        let link_target = std::fs::read_link(&entry).map_err(|_| ())?;
        let simplified = crate::fs_util::paths::simplify(&link_target);
        reject_network_path_against(Some(&root), &simplified.to_string_lossy(), &simplified)?;
    }
    let git_dir = if std::fs::metadata(&entry).map_err(|_| ())?.is_dir() {
        entry
    } else {
        let text = read_small(&entry)?;
        let target = strip_eol(&text).strip_prefix("gitdir: ").ok_or(())?;
        crate::worktrees::inventory::layout::resolve_git_pointer(&root, target).ok_or(())?
    };
    let common_rel = match std::fs::symlink_metadata(git_dir.join("commondir")) {
        Err(error) if error.kind() == ErrorKind::NotFound => ".".to_owned(),
        Ok(_) => strip_eol(&read_small(&git_dir.join("commondir"))?).to_owned(),
        Err(_) => return Err(()),
    };
    let resolved_git = crate::fs_util::paths::canonicalize(&git_dir).map_err(|_| ())?;
    if !crate::fs_util::paths::admits_canonical(Path::new(""), &root, &resolved_git) {
        return Err(());
    }
    let common_raw = crate::worktrees::inventory::layout::resolve_git_pointer(&resolved_git, &common_rel).ok_or(())?;
    let resolved_common = crate::fs_util::paths::canonicalize(&common_raw).map_err(|_| ())?;
    if !crate::fs_util::paths::admits_canonical(Path::new(""), &root, &resolved_common) {
        return Err(());
    }
    if resolved_git != resolved_common {
        let backlink = read_small(&resolved_git.join("gitdir"))?;
        let backlink = strip_eol(&backlink);
        let back_path = crate::worktrees::inventory::layout::resolve_git_pointer(&resolved_git, backlink).ok_or(())?;
        let back_parent = back_path.parent().ok_or(())?;
        crate::fs_util::paths::canonicalize(back_parent).map_err(|_| ())?;
    }
    if !valid_git_admin(&resolved_git, &resolved_common) {
        return Err(());
    }
    Ok(Some(StrictCheckout { root, admin: resolved_git, common: resolved_common }))
}

pub(crate) fn strict_discover_common_directory(dir: &Path) -> Result<Option<PathBuf>, ()> {
    strict_discover_checkout(dir).map(|found| found.map(|layout| layout.common))
}

const MAX_LINKED_WORKTREES: usize = 512;

/// Returns normalized (and canonicalized when live) checkout roots registered under `common`,
/// including the main checkout when `common` is `<main>/.git` and unpruned deleted worktrees.
/// Live paths are included only when they still resolve back to `common`.
pub(crate) fn linked_worktree_roots(common: &Path) -> Vec<PathBuf> {
    use std::io::ErrorKind;

    let Ok(checked_common) = crate::bench::checked_fixture_path(common) else {
        return Vec::new();
    };
    let Ok(common_real) = crate::fs_util::paths::canonicalize(checked_common.as_ref()) else {
        return Vec::new();
    };
    let mut roots = Vec::new();
    if common_real.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(".git"))
        && let Some(main_root) = common_real.parent()
        && strict_discover_common_directory(main_root).ok().flatten().as_deref() == Some(common_real.as_path())
    {
        roots.push(main_root.to_path_buf());
    }
    let Ok(entries) = std::fs::read_dir(common_real.join("worktrees")) else {
        return roots;
    };
    for entry in entries.take(MAX_LINKED_WORKTREES).flatten() {
        let admin = entry.path();
        let Ok(admin_meta) = std::fs::symlink_metadata(&admin) else {
            continue;
        };
        if !admin_meta.file_type().is_dir() {
            continue;
        }
        let gitdir_file = admin.join("gitdir");
        let Ok(gitdir_meta) = std::fs::symlink_metadata(&gitdir_file) else {
            continue;
        };
        if !gitdir_meta.file_type().is_file() {
            continue;
        }
        let Ok(text) = read_small_text(&gitdir_file) else {
            continue;
        };
        let target = strip_eol(&text).trim();
        let Some(git_file) = crate::worktrees::inventory::layout::resolve_git_pointer(&admin, target) else {
            continue;
        };
        if !git_file.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(".git")) {
            continue;
        }
        let Some(wt_root) = git_file.parent() else {
            continue;
        };
        let wt_norm = PathBuf::from(crate::fs_util::node_path::Style::host().normalize(&wt_root.to_string_lossy()));
        let wt_text = wt_norm.to_string_lossy();
        if reject_network_path_against(Some(&common_real), &wt_text, &wt_norm).is_err() {
            continue;
        }
        let Ok(checked_wt) = crate::bench::checked_fixture_path(&wt_norm) else {
            continue;
        };
        match std::fs::symlink_metadata(checked_wt.as_ref()) {
            Ok(_) => {
                if strict_discover_common_directory(checked_wt.as_ref()).ok().flatten().as_deref()
                    == Some(common_real.as_path())
                {
                    if let Ok(real) = crate::fs_util::paths::canonicalize(checked_wt.as_ref())
                        && real != wt_norm
                    {
                        roots.push(real);
                    }
                    roots.push(wt_norm);
                }
            }
            Err(err) if err.kind() == ErrorKind::NotFound => roots.push(wt_norm),
            Err(_) => {}
        }
    }
    roots
}

pub(super) async fn strict_checkout(dir: &Path) -> Result<Option<StrictCheckout>, ()> {
    let dir = dir.to_path_buf();
    tokio::task::spawn_blocking(move || strict_discover_checkout(&dir)).await.map_err(|_| ())?
}

pub(in crate::worktrees) async fn strict_common_directory(dir: &Path) -> Result<Option<PathBuf>, ()> {
    let dir = dir.to_path_buf();
    tokio::task::spawn_blocking(move || strict_discover_common_directory(&dir)).await.map_err(|_| ())?
}

pub(crate) async fn shares_common_directory_strict(left: &Path, right: &Path) -> Result<bool, ()> {
    let (left, right) = (left.to_path_buf(), right.to_path_buf());
    tokio::task::spawn_blocking(move || {
        let a = strict_discover_common_directory(&left)?;
        let b = strict_discover_common_directory(&right)?;
        Ok(a.is_some() && a == b)
    })
    .await
    .map_err(|_| ())?
}
pub(super) async fn repository_root(root: &Path) -> PathBuf {
    match crate::git_exec::run_probe(root, &["rev-parse", "--show-toplevel"], 16 * 1024)
        .await
        .ok()
        .and_then(|o| o.ok().ok())
    {
        Some(o) => {
            let trimmed = crate::fs_util::paths::normalize_git_output(o.text().trim()).into_owned();
            let fallback = root.to_path_buf();
            tokio::task::spawn_blocking(move || {
                if !crate::fs_util::paths::admits_for(Path::new(""), &fallback, &trimmed) {
                    return fallback;
                }
                crate::bench::checked_fixture_path(Path::new(&trimmed))
                    .and_then(crate::fs_util::paths::canonicalize)
                    .ok()
                    .filter(|real| crate::fs_util::paths::admits_canonical(Path::new(""), &fallback, real))
                    .unwrap_or(fallback)
            })
            .await
            .unwrap_or_else(|_| root.to_path_buf())
        }
        None => root.to_path_buf(),
    }
}
