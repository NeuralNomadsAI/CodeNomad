pub(crate) use crate::git_exec::config_watch::resolve_git_pointer;
use crate::git_exec::config_watch::{
    ConfigStamp, MetaStamp, config_stamp_unchecked, locate_git_layout, meta_stamp, small,
};
use crate::worktrees::linked::{conflict, native_error, physical_git};
use crate::{Error, Workspace, fs_util};
use std::path::{Path, PathBuf};

pub(super) type PreConfigStamps = (PathBuf, PathBuf, [Option<ConfigStamp>; 2]);

#[derive(Clone, Debug, Hash, PartialEq)]
pub(crate) struct Physical {
    pub(crate) root: PathBuf,
    pub(in crate::worktrees) common: PathBuf,
    pub(in crate::worktrees) admin: PathBuf,
    pub(super) root_id: String,
    pub(in crate::worktrees) common_id: String,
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

pub(super) fn config_stamp(path: &Path) -> Option<Option<ConfigStamp>> {
    crate::bench::checked_fixture_path(path).ok()?;
    config_stamp_unchecked(path)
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
    crate::git_exec::run_probe(path, &["rev-parse", "--git-common-dir"], 16 * 1024)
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

pub(in crate::worktrees) fn physical_checkout(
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
    let git_cache_gen = crate::git_exec::host_git::host_git_cache_generation();
    let args = ["rev-parse", "--path-format=absolute", "--show-toplevel", "--git-dir", "--git-common-dir"];
    match crate::git_exec::run_probe(&workspace.path, &args, 128 * 1024).await {
        Ok(out) if out.code == 0 => {
            crate::git_exec::host_git::record_host_git_available_if_current(git_cache_gen);
            Ok(RootCheckout::Git(parse_checkout(workspace.path.clone(), out.text(), pre).await.map(Box::new)))
        }
        Ok(out) if out.not_a_repository() => {
            crate::git_exec::host_git::record_host_git_available_if_current(git_cache_gen);
            Ok(RootCheckout::NonGit)
        }
        Err(err) if crate::git_exec::is_missing_git(&err) => Ok(RootCheckout::MissingGit),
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
    let git_cache_gen = crate::git_exec::host_git::host_git_cache_generation();
    let text = crate::git_exec::run_probe(
        path,
        &["rev-parse", "--path-format=absolute", "--show-toplevel", "--git-dir", "--git-common-dir"],
        128 * 1024,
    )
    .await?
    .ok()?
    .text();
    crate::git_exec::host_git::record_host_git_available_if_current(git_cache_gen);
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
