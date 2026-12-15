use crate::worktrees::linked::{conflict, native_error, physical, physical_git};
use crate::{Error, Workspace, fs_util};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Hash, PartialEq)]
pub(super) struct MetaStamp {
    modified: std::time::SystemTime,
    len: u64,
    #[cfg(unix)]
    extra: (u64, u64, i64, i64),
    #[cfg(windows)]
    extra: (u64, u64, u32),
}

fn meta_stamp(meta: &std::fs::Metadata) -> Option<MetaStamp> {
    #[cfg(unix)]
    let extra = {
        use std::os::unix::fs::MetadataExt;
        (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec())
    };
    #[cfg(windows)]
    let extra = {
        use std::os::windows::fs::MetadataExt;
        (meta.last_write_time(), meta.creation_time(), meta.file_attributes())
    };
    Some(MetaStamp { modified: meta.modified().ok()?, len: meta.len(), extra })
}

#[derive(Clone, Debug, Hash, PartialEq)]
pub(crate) struct ConfigStamp {
    entry: MetaStamp,
    identity: Option<String>,
    target: Option<(PathBuf, MetaStamp, String)>,
}

pub(super) type PreConfigStamps = (PathBuf, PathBuf, [Option<ConfigStamp>; 2]);

#[derive(Clone, Debug, Hash, PartialEq)]
pub(crate) struct Physical {
    pub(super) root: PathBuf,
    pub(super) common: PathBuf,
    pub(super) admin: PathBuf,
    pub(super) root_id: String,
    pub(super) common_id: String,
    pub(super) admin_id: String,
    pub(super) marker: Option<Vec<u8>>,
    pub(super) backlink: Option<Vec<u8>>,
    pub(super) common_marker: Option<Vec<u8>>,
    pub(super) stamp: [Option<ConfigStamp>; 2],
    pub(super) ancestors: Vec<(PathBuf, [Option<MetaStamp>; 3])>,
}

pub(in crate::worktrees) const CONFIG_CHANGED_ERROR: &str = "Git configuration changed during worktree validation";

pub(super) fn config_changed_error() -> Error {
    crate::error(axum::http::StatusCode::BAD_REQUEST, CONFIG_CHANGED_ERROR)
}

fn file_identity_stamp(path: &Path) -> Option<String> {
    // On Unix, `meta_stamp` already captures `(dev, ino, ctime, ctime_nsec)` from `lstat`/`stat`
    // without opening the file, so a replaced POSIX FIFO can never stall an open() call.
    #[cfg(unix)]
    {
        let _ = path;
        Some(String::new())
    }
    #[cfg(not(unix))]
    {
        fs_util::host_identity(path).ok()
    }
}

pub(super) fn config_stamp(path: &Path) -> Option<Option<ConfigStamp>> {
    crate::bench::checked_fixture_path(path).ok()?;
    config_stamp_unchecked(path)
}

pub(crate) fn config_stamp_unchecked(path: &Path) -> Option<Option<ConfigStamp>> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Some(Some(ConfigStamp {
            entry: meta_stamp(&meta)?,
            identity: Some(file_identity_stamp(path)?),
            target: None,
        })),
        Ok(meta) if meta.file_type().is_symlink() => {
            let entry = meta_stamp(&meta)?;
            // Represent a dangling config symlink (e.g. unused `config.worktree`) with `target: None`
            // rather than failing the inventory scan (TS `git-worktrees.ts:72-85`).
            match crate::fs_util::paths::canonicalize(path) {
                Ok(real) => match std::fs::metadata(&real) {
                    Ok(target_meta) if target_meta.is_file() => {
                        let id = file_identity_stamp(&real)?;
                        Some(Some(ConfigStamp {
                            entry,
                            identity: None,
                            target: Some((real, meta_stamp(&target_meta)?, id)),
                        }))
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        Some(Some(ConfigStamp { entry, identity: None, target: None }))
                    }
                    _ => None,
                },
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    Some(Some(ConfigStamp { entry, identity: None, target: None }))
                }
                Err(_) => None,
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(None),
        _ => None,
    }
}

#[derive(Debug)]
enum MarkerError {
    Conflict(&'static str),
    Native,
}

impl MarkerError {
    #[track_caller]
    fn into_error(self) -> Error {
        match self {
            Self::Conflict(message) => conflict(message),
            Self::Native => native_error(),
        }
    }
}

fn small(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    std::fs::symlink_metadata(path).ok().filter(|m| m.is_file() && m.len() <= 4096)?;
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NONBLOCK);
    }
    let file = opts.open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > 4096 {
        return None;
    }
    let mut value = Vec::new();
    file.take(4097).read_to_end(&mut value).ok()?;
    (value.len() <= 4096).then_some(value)
}

fn ancestor_markers(opened: &Path, root: &Path) -> Option<Vec<(PathBuf, [Option<MetaStamp>; 3])>> {
    let mut out = Vec::new();
    let mut cur = opened.to_path_buf();
    while cur != root {
        let stamps = [".git", "HEAD", "commondir"]
            .map(|name| std::fs::symlink_metadata(cur.join(name)).ok().and_then(|meta| meta_stamp(&meta)));
        out.push((cur.clone(), stamps));
        if !cur.pop() {
            return None;
        }
    }
    Some(out)
}

#[cfg(windows)]
fn is_local_git_target(anchor: &Path, text: &str) -> bool {
    if text.is_empty() || text.len() > 32_768 || text.contains('\0') {
        return false;
    }
    let b = text.as_bytes();
    let sep = |c: u8| c == b'\\' || c == b'/';
    if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && sep(b[2]) && !text[2..].contains(':') {
        return true;
    }
    crate::fs_util::paths::unc_share_absolute(text) && crate::fs_util::paths::same_unc_share(anchor, Path::new(text))
}

/// Normalizes and validates a Git pointer target (`gitdir:`, `commondir`, `admin/gitdir`) against
/// `anchor` before any filesystem I/O, refusing device/verbatim prefixes, drive-relative paths,
/// and cross-share UNC targets while admitting Git for Windows `//server/share/…` on the same share.
pub(crate) fn resolve_git_pointer(anchor: &Path, raw: &str) -> Option<PathBuf> {
    let normalized = crate::fs_util::paths::normalize_git_output(raw);
    let text = normalized.as_ref();
    if text.is_empty() || text.len() > 32_768 || text.contains('\0') {
        return None;
    }
    #[cfg(windows)]
    {
        let b = text.as_bytes();
        if b.starts_with(b"//")
            || b.starts_with(b"\\/")
            || b.starts_with(b"/\\")
            || b.starts_with(b"\\??\\")
            || b.starts_with(b"\\\\.\\")
            || b.starts_with(b"\\\\?\\")
        {
            return None;
        }
        if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
            return is_local_git_target(anchor, text).then(|| PathBuf::from(text));
        }
        if b.starts_with(b"\\\\") {
            return is_local_git_target(anchor, text).then(|| PathBuf::from(text));
        }
        if b[0] == b'\\' || b[0] == b'/' || text.contains(':') {
            return None;
        }
        Some(anchor.join(text))
    }
    #[cfg(not(windows))]
    {
        if text.starts_with("\\\\") {
            return None;
        }
        let p = Path::new(text);
        Some(if p.is_absolute() { p.to_path_buf() } else { anchor.join(p) })
    }
}

impl Physical {
    pub(super) fn checkout_identity(&self) -> [(&Path, &str); 3] {
        [(&self.root, &self.root_id), (&self.admin, &self.admin_id), (&self.common, &self.common_id)]
    }

    pub(super) fn live_common(&self) -> bool {
        crate::fs_util::paths::canonicalize(&self.common).ok().as_deref() == Some(self.common.as_path())
            && fs_util::directory_identity(&self.common).ok().as_ref() == Some(&self.common_id)
            && config_stamp(&self.common.join("config")).as_ref() == Some(&self.stamp[0])
            && std::fs::metadata(self.common.join("objects")).is_ok()
            && std::fs::metadata(self.common.join("refs")).is_ok()
    }

    pub(super) fn live_with_verified_common(&self) -> bool {
        self.live_with_verified_common_inner(false)
    }

    pub(super) fn live_with_verified_common_inner(&self, root_canonical_verified: bool) -> bool {
        let canonical = |path: &Path| crate::fs_util::paths::canonicalize(path).ok().as_deref() == Some(path);
        (root_canonical_verified || canonical(&self.root))
            && canonical(&self.admin)
            && fs_util::directory_identity(&self.root).ok().as_ref() == Some(&self.root_id)
            && fs_util::directory_identity(&self.admin).ok().as_ref() == Some(&self.admin_id)
            && crate::worktrees::ownership::valid_git_head(&self.admin)
            && config_stamp(&self.admin.join("config.worktree")).as_ref() == Some(&self.stamp[1])
            && match (&self.marker, &self.backlink, &self.common_marker) {
                (Some(marker), Some(backlink), Some(common_marker)) => {
                    linked_markers(&self.root, &self.admin, &self.common)
                        .is_ok_and(|[m, b, c]| &m == marker && &b == backlink && &c == common_marker)
                }
                (Some(marker), None, None) => {
                    separate_marker(&self.root, &self.common).is_ok_and(|m| &m == marker)
                        && std::fs::symlink_metadata(self.admin.join("commondir"))
                            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
                }
                (None, None, None) => std::fs::symlink_metadata(self.admin.join("commondir"))
                    .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound),
                _ => false,
            }
    }

    pub(in crate::worktrees) fn live(&self) -> bool {
        self.live_common() && self.live_with_verified_common()
    }

    /// Also verifies that `opened` still canonicalizes to itself and intermediate discovery markers
    /// (`.git`, `HEAD`, `commondir`) between `opened` and `self.root` are unchanged since probing.
    pub(in crate::worktrees) fn live_for(&self, opened: &Path) -> bool {
        self.live()
            && crate::fs_util::paths::canonicalize(opened).ok().as_deref() == Some(opened)
            && ancestor_markers(opened, &self.root).as_ref() == Some(&self.ancestors)
    }

    fn same_live_layout(&self, other: &Self) -> bool {
        self.root == other.root
            && self.admin == other.admin
            && self.common == other.common
            && self.root_id == other.root_id
            && self.admin_id == other.admin_id
            && self.common_id == other.common_id
            && self.stamp == other.stamp
            && self.marker == other.marker
            && self.backlink == other.backlink
            && self.common_marker == other.common_marker
    }

    pub(super) fn shares_common(&self, other: &Self) -> bool {
        self.common == other.common && self.common_id == other.common_id && self.stamp[0] == other.stamp[0]
    }

    /// Re-verifies `self` for `opened` plus `main` without re-checking the identical checkout
    /// on main-worktree workspaces or re-checking a shared `common` directory twice.
    pub(in crate::worktrees) fn live_with_main_for(&self, opened: &Path, main: &Self) -> bool {
        if !self.live_for(opened) {
            return false;
        }
        if self.same_live_layout(main) {
            return true;
        }
        if self.shares_common(main) { main.live_with_verified_common() } else { main.live() }
    }
}

/// The checkout's `.git`, its `gitdir:` admin directory, or an administrative backlink
/// (`gitdir` / `commondir`) is missing (`ENOENT`, TS `readCheckoutIdentity` / `native-worktrees.ts:135-150`).
pub(super) fn git_layout_gone(root: &Path) -> bool {
    let marker = root.join(".git");
    match std::fs::symlink_metadata(&marker) {
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        Ok(meta) if meta.is_file() => {
            small(&marker).and_then(|bytes| String::from_utf8(bytes).ok()).is_some_and(|text| {
                text.lines().find_map(|line| line.strip_prefix("gitdir:")).is_some_and(|dir| {
                    let Some(dir) = resolve_git_pointer(root, dir.trim()) else {
                        return false;
                    };
                    if std::fs::symlink_metadata(&dir).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
                        return true;
                    }
                    // A linked worktree whose `admin/gitdir` backlink or `admin/commondir` disappeared
                    // mid-removal is gone (TS `readCheckoutIdentity` throws ENOENT).
                    let is_linked = dir.parent().and_then(|p| p.file_name()).is_some_and(|n| n == "worktrees");
                    is_linked
                        && (std::fs::symlink_metadata(dir.join("gitdir"))
                            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                            || std::fs::symlink_metadata(dir.join("commondir"))
                                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound))
                })
            })
        }
        Ok(_) => false,
    }
}

/// A readable Git checkout or a verified non-Git local directory: TS `sharesGitCommonDirectory`
/// (`strict: true`) proves departure (`false` -> `session_located_elsewhere`) for both another
/// Git checkout and a readable non-Git folder, while throwing on unreadable/I/O errors.
pub async fn readable_checkout(path: &Path) -> bool {
    if crate::diagnostics::suppress(checkout(path)).await.is_ok() {
        return true;
    }
    crate::git::run_probe(path, &["rev-parse", "--git-common-dir"], 16 * 1024)
        .await
        .ok()
        .is_some_and(|out| out.not_a_repository())
}

fn linked_markers(root: &Path, admin: &Path, common: &Path) -> Result<[Vec<u8>; 3], MarkerError> {
    if admin.parent() != Some(common.join("worktrees").as_path()) {
        return Err(MarkerError::Conflict("Foreign worktree administration"));
    }
    let marker = small(&root.join(".git")).ok_or(MarkerError::Native)?;
    let gitdir = std::str::from_utf8(&marker)
        .ok()
        .and_then(|text| text.trim_end().strip_prefix("gitdir: "))
        .filter(|path| !path.is_empty())
        .ok_or(MarkerError::Native)?;
    let gitdir_path = resolve_git_pointer(root, gitdir).ok_or(MarkerError::Conflict("Git worktree marker changed"))?;
    if crate::fs_util::paths::canonicalize(&gitdir_path).ok().as_deref() != Some(admin) {
        return Err(MarkerError::Conflict("Git worktree marker changed"));
    }
    let backlink = small(&admin.join("gitdir")).ok_or(MarkerError::Native)?;
    let text = std::str::from_utf8(&backlink).map_err(|_| MarkerError::Native)?.trim_end();
    let backlink_path = resolve_git_pointer(admin, text).ok_or(MarkerError::Conflict("Foreign Git backlink"))?;
    if crate::fs_util::paths::canonicalize(&backlink_path).ok().as_ref() != Some(&root.join(".git")) {
        return Err(MarkerError::Conflict("Foreign Git backlink"));
    }
    let common_marker = small(&admin.join("commondir")).ok_or(MarkerError::Native)?;
    let text = std::str::from_utf8(&common_marker).map_err(|_| MarkerError::Native)?.trim_end();
    let common_path = resolve_git_pointer(admin, text).ok_or(MarkerError::Conflict("Foreign Git common directory"))?;
    if crate::fs_util::paths::canonicalize(&common_path).ok().as_deref() != Some(common) {
        return Err(MarkerError::Conflict("Foreign Git common directory"));
    }
    Ok([marker, backlink, common_marker])
}

fn separate_marker(root: &Path, common: &Path) -> Result<Vec<u8>, MarkerError> {
    let dot_git = root.join(".git");
    if std::fs::symlink_metadata(&dot_git).is_ok_and(|meta| meta.file_type().is_symlink())
        && std::fs::metadata(&dot_git).is_ok_and(|meta| meta.is_dir())
        && crate::fs_util::paths::canonicalize(&dot_git).ok().as_deref() == Some(common)
    {
        return Ok(Vec::new());
    }
    let marker = small(&dot_git).ok_or(MarkerError::Native)?;
    let gitdir = std::str::from_utf8(&marker)
        .ok()
        .and_then(|text| text.trim_end().strip_prefix("gitdir: "))
        .filter(|path| !path.is_empty())
        .ok_or(MarkerError::Native)?;
    let gitdir_path =
        resolve_git_pointer(root, gitdir).ok_or(MarkerError::Conflict("External Git directory is unavailable"))?;
    if crate::fs_util::paths::canonicalize(&gitdir_path).ok().as_deref() != Some(common) {
        return Err(MarkerError::Conflict("External Git directory is unavailable"));
    }
    Ok(marker)
}

pub(crate) fn pre_config_stamps(path: &Path, exact_root: bool) -> Option<(PathBuf, PathBuf, [Option<ConfigStamp>; 2])> {
    let (_root, common, admin) = locate_git_layout(path, exact_root)?;
    let s0 = config_stamp(&common.join("config"))?;
    let s1 = config_stamp(&admin.join("config.worktree"))?;
    Some((common, admin, [s0, s1]))
}

pub(crate) fn locate_git_layout(path: &Path, exact_root: bool) -> Option<(PathBuf, PathBuf, PathBuf)> {
    let mut cur = crate::fs_util::paths::canonicalize(crate::bench::checked_fixture_path(path).ok()?).ok()?;
    if exact_root && cur != path {
        return None;
    }
    loop {
        let marker = cur.join(".git");
        // Keep this filesystem walk in the same scope as Git's fixture ceiling.
        crate::bench::checked_fixture_path(&marker).ok()?;
        match std::fs::symlink_metadata(&marker) {
            Ok(meta) if meta.is_dir() || meta.file_type().is_symlink() && std::fs::metadata(&marker).ok()?.is_dir() => {
                let common = crate::fs_util::paths::canonicalize(&marker).ok()?;
                return Some((cur, common.clone(), common));
            }
            Ok(meta) if meta.is_file() => {
                let bytes = small(&marker)?;
                let gitdir = std::str::from_utf8(&bytes)
                    .ok()
                    .and_then(|t| t.trim_end().strip_prefix("gitdir: "))
                    .filter(|s| !s.is_empty())?;
                let admin_path = resolve_git_pointer(&cur, gitdir)?;
                let checked = |anchor: &Path, path: &Path| {
                    if !crate::bench::isolated_opencode() {
                        return crate::fs_util::paths::canonicalize(path).ok();
                    }
                    let normalized = fs_util::node_path::Style::host().normalize(path.to_str()?);
                    physical(Path::new(""), anchor, &normalized)
                };
                let admin = checked(&cur, &admin_path)?;
                let common_marker = admin.join("commondir");
                let common = if std::fs::symlink_metadata(&common_marker)
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                {
                    // A standalone Git directory has no `commondir` marker.
                    admin.clone()
                } else if let Some(cb) = small(&common_marker) {
                    let ct = std::str::from_utf8(&cb).ok()?.trim_end();
                    let common_path = resolve_git_pointer(&admin, ct)?;
                    checked(&admin, &common_path)?
                } else {
                    admin.clone()
                };
                return Some((cur, common, admin));
            }
            _ => {}
        }
        if exact_root || !cur.pop() {
            return None;
        }
    }
}

pub(crate) enum RootCheckout {
    Git(Result<Box<Physical>, Error>),
    /// Confirmed non-Git directory (`git rev-parse` exited 128 with `"not a git repository"`).
    NonGit,
    /// Non-ENOENT `rev-parse` failure: display falls back to `isGitRepo: false`, while authority checks fail closed.
    FallbackNonGit,
    MissingGit,
}

async fn parse_checkout(
    opened: PathBuf,
    text: String,
    pre: Option<(PathBuf, PathBuf, [Option<ConfigStamp>; 2])>,
) -> Result<Physical, Error> {
    inventory_read(move || {
        let mut lines = text.lines();
        let root = lines.next().and_then(|s| physical_git(Path::new(""), &opened, s)).ok_or_else(|| native_error())?;
        let admin = lines.next().and_then(|s| physical_git(Path::new(""), &opened, s)).ok_or_else(|| native_error())?;
        let common =
            lines.next().and_then(|s| physical_git(Path::new(""), &opened, s)).ok_or_else(|| native_error())?;
        if lines.next().is_some() {
            return Err(native_error());
        }
        physical_checkout(&opened, root, admin, common, pre)
    })
    .await
    .map_err(|_| native_error())?
}

pub(super) fn physical_checkout(
    opened: &Path,
    root: PathBuf,
    admin: PathBuf,
    common: PathBuf,
    pre: Option<(PathBuf, PathBuf, [Option<ConfigStamp>; 2])>,
) -> Result<Physical, Error> {
    let (marker, backlink, common_marker) = if admin == common {
        if common != root.join(".git") {
            (Some(separate_marker(&root, &common).map_err(|err| err.into_error())?), None, None)
        } else {
            (None, None, None)
        }
    } else {
        let [marker, backlink, common_marker] =
            linked_markers(&root, &admin, &common).map_err(|err| err.into_error())?;
        (Some(marker), Some(backlink), Some(common_marker))
    };
    let stamp = [
        config_stamp(&common.join("config")).ok_or_else(|| native_error())?,
        config_stamp(&admin.join("config.worktree")).ok_or_else(|| native_error())?,
    ];
    if let Some((pre_common, pre_admin, pre_stamp)) = pre
        && pre_common == common
        && pre_admin == admin
        && pre_stamp != stamp
    {
        return Err(config_changed_error());
    }
    if std::fs::symlink_metadata(admin.join("HEAD")).is_err() {
        return Err(native_error());
    }
    let opened = crate::fs_util::paths::canonicalize(opened).map_err(|_| native_error())?;
    let ancestors = ancestor_markers(&opened, &root).ok_or_else(|| native_error())?;
    Ok(Physical {
        stamp,
        root_id: fs_util::directory_identity(&root).map_err(|_| native_error())?,
        admin_id: fs_util::directory_identity(&admin).map_err(|_| native_error())?,
        common_id: fs_util::directory_identity(&common).map_err(|_| native_error())?,
        root,
        admin,
        common,
        marker,
        backlink,
        common_marker,
        ancestors,
    })
}

pub(super) async fn precheck_root(workspace: &Workspace) -> Result<Option<PreConfigStamps>, Error> {
    let path = workspace.path.clone();
    let (canonical_ok, pre) = inventory_read(move || {
        let ok = crate::fs_util::paths::canonicalize(&path).ok().as_ref() == Some(&path);
        let pre = ok.then(|| pre_config_stamps(&path, false)).flatten();
        (ok, pre)
    })
    .await
    .unwrap_or((false, None));
    if !canonical_ok {
        crate::bench::route_trace(format_args!("root-proof canonical path changed"));
        return Err(crate::worktrees::probe_error());
    }
    Ok(pre)
}

pub(super) async fn probe_root_checkout_with_pre(
    workspace: &Workspace,
    pre: Option<PreConfigStamps>,
) -> Result<RootCheckout, Error> {
    let git_cache_gen = crate::opencode::proxy::host_git_cache_generation();
    let args = ["rev-parse", "--path-format=absolute", "--show-toplevel", "--git-dir", "--git-common-dir"];
    match crate::git::run_probe(&workspace.path, &args, 128 * 1024).await {
        Ok(out) if out.code == 0 => {
            crate::opencode::proxy::record_host_git_available_if_current(git_cache_gen);
            Ok(RootCheckout::Git(parse_checkout(workspace.path.clone(), out.text(), pre).await.map(Box::new)))
        }
        Ok(out) if out.not_a_repository() => {
            crate::opencode::proxy::record_host_git_available_if_current(git_cache_gen);
            Ok(RootCheckout::NonGit)
        }
        Err(err) if crate::git::is_missing_git(&err) => Ok(RootCheckout::MissingGit),
        Ok(out) => {
            crate::bench::route_trace(format_args!("root-proof git exited {}", out.code));
            Ok(RootCheckout::FallbackNonGit)
        }
        Err(_) => {
            crate::bench::route_trace(format_args!("root-proof git failed"));
            Ok(RootCheckout::FallbackNonGit)
        }
    }
}

/// Single `git::run_probe` root probe (`PROBE_SLOTS` + 15 s) that simultaneously classifies
/// non-Git / missing-Git workspaces and captures the root `Physical` checkout so
/// `catalogue` / `repo_target` / `worktrees::list` never spawn `rev-parse` twice.
pub(crate) async fn probe_root_checkout(workspace: &Workspace) -> Result<RootCheckout, Error> {
    let pre = precheck_root(workspace).await?;
    probe_root_checkout_with_pre(workspace, pre).await
}

pub(super) async fn checkout(path: &Path) -> Result<Physical, Error> {
    // Capture config stamps BEFORE `git rev-parse` (TS `git-worktrees.ts:92-135`) so a mid-probe
    // config edit cannot pair an old `rev-parse` root with a newly written config stamp.
    let pre = inventory_read({
        let path = path.to_path_buf();
        move || pre_config_stamps(&path, false)
    })
    .await
    .ok()
    .flatten();
    let git_cache_gen = crate::opencode::proxy::host_git_cache_generation();
    let text = crate::git::run_probe(
        path,
        &["rev-parse", "--path-format=absolute", "--show-toplevel", "--git-dir", "--git-common-dir"],
        128 * 1024,
    )
    .await?
    .ok()?
    .text();
    crate::opencode::proxy::record_host_git_available_if_current(git_cache_gen);
    parse_checkout(path.to_path_buf(), text, pre).await
}

/// Keep the caller's diagnostic policy while proving filesystem ownership on a worker.
pub(in crate::worktrees) fn inventory_read<T: Send + 'static>(
    read: impl FnOnce() -> T + Send + 'static,
) -> tokio::task::JoinHandle<T> {
    let suppressed = crate::diagnostics::is_suppressed();
    #[cfg(test)]
    let capture = crate::diagnostics::test_capture_current();
    tokio::task::spawn_blocking(move || {
        let run = move || if suppressed { crate::diagnostics::suppress_sync(read) } else { read() };
        #[cfg(test)]
        {
            crate::diagnostics::with_test_capture_sync(capture, run)
        }
        #[cfg(not(test))]
        {
            run()
        }
    })
}

#[cfg(test)]
mod layout_tests {
    use super::super::scan::{RootVerifier, sibling_checkout};
    use super::{checkout, git_layout_gone, linked_markers};

    #[test]
    fn a_registration_without_git_layout_is_gone() {
        let base = crate::shared::test_dir("layout");
        let tree = base.join("tree");
        let admin = base.join("admin");
        std::fs::create_dir_all(&tree).unwrap();
        assert!(git_layout_gone(&tree), "no .git");
        std::fs::write(tree.join(".git"), format!("gitdir: {}\n", admin.display())).unwrap();
        assert!(git_layout_gone(&tree), "administrative directory removed");
        std::fs::create_dir_all(&admin).unwrap();
        assert!(!git_layout_gone(&tree), "complete linked layout");
        std::fs::remove_file(tree.join(".git")).unwrap();
        std::fs::create_dir_all(tree.join(".git")).unwrap();
        assert!(!git_layout_gone(&tree), "main checkout directory");
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[tokio::test]
    async fn a_changed_common_directory_invalidates_a_captured_layout() {
        let base = crate::shared::test_dir("worktree-common-directory");
        let root = base.join("root");
        let tree = base.join("tree");
        std::fs::create_dir_all(&root).unwrap();
        for args in [
            &["init", "-q"][..],
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "commit",
                "-qm",
                "initial",
                "--allow-empty",
            ],
            &["worktree", "add", "--quiet", "--detach", tree.to_str().unwrap(), "HEAD"],
        ] {
            let output = crate::git::command(&root, args).output().await.unwrap();
            assert!(
                output.status.success(),
                "git {:?} failed ({:?}): {}",
                args,
                output.status,
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let main_layout = checkout(&root).await.unwrap();
        assert!(main_layout.live());
        let layout = checkout(&tree).await.unwrap();
        assert!(layout.live());
        let captured = sibling_checkout(&layout.root, &base, RootVerifier::Filesystem, None).await.unwrap().unwrap();
        assert_eq!(captured, layout);
        let worktree_config = layout.admin.join("config.worktree");
        std::fs::write(&worktree_config, "[core]\n\tworktree = elsewhere\n").unwrap();
        assert!(!captured.live(), "a config file created after capture revokes the proof");
        std::fs::remove_file(worktree_config).unwrap();
        let backlink = layout.admin.join("gitdir");
        let original_backlink = std::fs::read(&backlink).unwrap();
        std::fs::write(&backlink, format!("{}\n", root.join(".git").display())).unwrap();
        assert!(sibling_checkout(&layout.root, &base, RootVerifier::Filesystem, None).await.is_err());
        std::fs::write(backlink, original_backlink).unwrap();
        let marker = tree.join(".git");
        let original = std::fs::read(&marker).unwrap();
        std::fs::write(&marker, format!("gitdir: {}\n", layout.common.display())).unwrap();
        assert!(linked_markers(&layout.root, &layout.admin, &layout.common).is_err());
        std::fs::write(&marker, original).unwrap();
        std::fs::write(layout.admin.join("commondir"), format!("{}\n", base.display())).unwrap();
        assert!(sibling_checkout(&layout.root, &base, RootVerifier::Filesystem, None).await.is_err());
        assert!(!layout.live());
        std::fs::write(main_layout.admin.join("commondir"), "../elsewhere\n").unwrap();
        assert!(!main_layout.live());
        std::fs::remove_dir_all(base).unwrap();
    }
}
