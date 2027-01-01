use super::layout::Physical;
use crate::worktrees::linked::{missing, physical_git};
use crate::{Error, Workspace};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Hash, PartialEq)]
pub struct Tree {
    pub path: PathBuf,
    pub service: String,
    pub slug: String,
    pub(crate) branch: Option<String>,
    pub(crate) head: Option<String>,
    pub(in crate::worktrees) service_root: String,
    pub nested_missing: bool,
    pub(in crate::worktrees) removable: bool,
    pub(super) layout: Physical,
    pub(super) identity: Option<String>,
    /// When a sibling worktree's projected subfolder is a symlink into a verified worktree of
    /// the same repository, stores `(link_path, resolved_target, target_layout, target_id)`
    /// so `Tree.path` remains inside the sibling worktree (never directing Git staging into
    /// another worktree) while media/history ownership checks validate the resolved target
    /// and the target checkout's own Git layout.
    pub(super) projected_link: Option<Box<(PathBuf, PathBuf, Physical, String)>>,
}

impl Tree {
    #[cfg(test)]
    pub(in crate::worktrees) fn test_stub(root: PathBuf, common: PathBuf, slug: &str, branch: Option<&str>) -> Self {
        let service = root.to_string_lossy().into_owned();
        Self {
            path: root.clone(),
            service: service.clone(),
            slug: slug.into(),
            branch: branch.map(str::to_string),
            head: None,
            service_root: service,
            nested_missing: false,
            removable: true,
            layout: Physical {
                admin: root.join(".git"),
                root,
                common,
                root_id: String::new(),
                common_id: String::new(),
                admin_id: String::new(),
                marker: None,
                backlink: None,
                common_marker: None,
                stamp: [None, None],
                ancestors: Vec::new(),
            },
            identity: None,
            projected_link: None,
        }
    }

    pub(in crate::worktrees) fn from_physical_projection(
        path: PathBuf,
        layout: Physical,
        slug: String,
    ) -> Option<Self> {
        let nested_missing = std::fs::symlink_metadata(&path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        let identity = if nested_missing { None } else { Some(crate::fs_util::directory_identity(&path).ok()?) };
        let service = path.to_string_lossy().into_owned();
        let service_root = layout.root.to_string_lossy().into_owned();
        let removable = slug != "root" && layout.admin != layout.common;
        Some(Self {
            path,
            service,
            slug,
            branch: None,
            head: None,
            service_root,
            nested_missing,
            removable,
            layout,
            identity,
            projected_link: None,
        })
    }

    pub fn registered(&self) -> &Path {
        &self.layout.root
    }

    pub(crate) fn common_dir(&self) -> &Path {
        &self.layout.common
    }

    pub(crate) fn layout_live_for(&self, opened: &Path) -> bool {
        self.layout.live_for(opened)
    }

    pub(crate) fn same_physical_checkout(&self, other: &Self) -> bool {
        self.layout.checkout_identity() == other.layout.checkout_identity()
    }

    pub(in crate::worktrees) fn target_root(&self) -> &Path {
        self.projected_link.as_ref().map_or(&self.layout.root, |link| link.2.root.as_path())
    }

    pub(in crate::worktrees) fn same_destination(&self, other: &Self) -> bool {
        self.same_physical_checkout(other)
            && self.service_root == other.service_root
            && self.service == other.service
            && self.path == other.path
            && self.identity == other.identity
            && self.nested_missing == other.nested_missing
            && self.projected_link == other.projected_link
    }

    pub(in crate::worktrees) fn media_path_len(&self) -> usize {
        self.projected_link.as_ref().map_or(&self.path, |link| &link.1).as_os_str().len()
    }

    fn link_live(&self) -> bool {
        self.projected_link
            .as_ref()
            .is_none_or(|link| crate::fs_util::paths::canonicalize(&link.0).ok().as_ref() == Some(&link.1))
    }

    pub(in crate::worktrees) fn public(&self) -> Value {
        let label = self.branch.clone().unwrap_or_else(|| {
            format!(
                "{} @ {}",
                self.layout.root.file_name().unwrap_or_default().to_string_lossy(),
                self.head.as_deref().and_then(|h| h.get(..7)).unwrap_or("HEAD")
            )
        });
        let mut row = json!({"slug":self.slug,"label":label,"kind":if self.slug=="root"{"root"}else{"worktree"},
            "directory":self.path,"registeredDirectory":self.layout.root,"serviceDirectory":self.service,
            "serviceRoot":self.service_root,"removable":self.removable});
        if let Some(v) = &self.branch {
            row["branch"] = json!(v);
        }
        if let Some(v) = &self.head {
            row["head"] = json!(v);
        }
        if self.nested_missing {
            row["nestedFolderMissing"] = json!(true);
        }
        row
    }

    pub fn direct_folder(&self) -> bool {
        !self.nested_missing && self.identity.is_some() && self.projected_link.is_none()
    }

    /// `true` when this tree is the checkout root itself (`path == layout.root`) and its
    /// directory identity equals `layout.root_id`, meaning `layout.live_for` already verified it.
    pub(crate) fn identity_verified_by_root_layout(&self) -> bool {
        self.direct_folder()
            && self.path == self.layout.root
            && self.identity.as_deref() == Some(self.layout.root_id.as_str())
    }

    /// Re-verifies only `self.path`'s directory identity when `self.layout.live_for` already ran.
    pub(crate) fn path_identity_live(&self) -> bool {
        self.direct_folder() && crate::fs_util::directory_identity(&self.path).ok() == self.identity
    }

    /// Re-verifies a sibling checkout's `contains_live(&self.path)` without re-checking the
    /// shared `common` directory when `root` was just verified live.
    pub(crate) fn contains_live_with_verified_root(&self, root: &Tree) -> bool {
        if !self.direct_folder() {
            return false;
        }
        let layout_ok = if self.layout.shares_common(&root.layout) {
            self.layout.live_with_verified_common()
        } else {
            self.layout.live()
        };
        layout_ok
            && self.link_live()
            && (self.identity_verified_by_root_layout()
                || crate::fs_util::directory_identity(&self.path).ok() == self.identity)
    }

    /// Worktree creation source (`native-worktrees.ts:209-218`): accepts both direct project
    /// folders and sibling checkouts whose projected subfolder symlinks within the same repo.
    pub fn creatable_source(&self) -> bool {
        !self.nested_missing && (self.identity.is_some() || self.projected_link.is_some())
    }

    pub fn source_live(&self) -> bool {
        if let Some(link) = &self.projected_link {
            let (_, target, _, _) = link.as_ref();
            self.contains_media(target)
        } else {
            self.contains_live(&self.path)
        }
    }

    /// Relative folder path to verify in the starting commit (`git-worktrees.ts:149-154`):
    /// uses the symlinked source folder's prefix within its checkout when `projected_link` is set.
    pub fn source_relative(&self, workspace_path: &Path, root_registered: &Path) -> Option<PathBuf> {
        if let Some(link) = &self.projected_link {
            let (_, target, target_layout, _) = link.as_ref();
            target.strip_prefix(&target_layout.root).ok().map(Path::to_path_buf)
        } else {
            workspace_path.strip_prefix(root_registered).ok().map(Path::to_path_buf)
        }
    }

    pub(in crate::worktrees) fn owns_path(&self, dir: &Path) -> bool {
        self.owns_path_with_common(dir, None, false)
    }

    /// Reuses an already-verified common Git directory from the same blocking pass and avoids
    /// repeating `canonicalize` / `directory_identity` on `self.layout.root` when `dir` was
    /// already canonicalized and equals `self.layout.root`.
    pub(in crate::worktrees) fn owns_path_with_common(
        &self,
        dir: &Path,
        verified_common: Option<&Physical>,
        dir_already_canonical: bool,
    ) -> bool {
        if self.path != dir || self.nested_missing || self.projected_link.is_some() || self.identity.is_none() {
            return false;
        }
        let root_matches_dir = self.layout.root == dir;
        let layout_ok = if verified_common.is_some_and(|common| self.layout.shares_common(common)) {
            self.layout.live_with_verified_common_inner(dir_already_canonical && root_matches_dir)
        } else {
            self.layout.live_common()
                && self.layout.live_with_verified_common_inner(dir_already_canonical && root_matches_dir)
        };
        if !layout_ok || !self.link_live() {
            return false;
        }
        if self.identity_verified_by_root_layout() {
            return true;
        }
        crate::fs_util::directory_identity(dir).ok() == self.identity
    }

    pub(crate) fn live_for(&self, opened: &Path) -> bool {
        self.layout.live_for(opened)
    }

    /// Every checkout and Git administration directory verified by `live` / `live_for` paired with
    /// any directory identity already held in memory (zero extra filesystem syscalls), so a
    /// publication guard can watch `.git` markers and worktree admin files (`gitdir`, `commondir`,
    /// `HEAD`, `config`, `config.worktree`) and detect silent directory replacement on the fast path.
    pub(crate) fn watch_targets(&self, opened: Option<&Path>) -> Vec<(PathBuf, Option<String>)> {
        let non_empty = |s: &str| (!s.is_empty()).then(|| s.to_owned());
        let mut targets: Vec<(PathBuf, Option<String>)> = Vec::new();
        let mut push = |p: PathBuf, id: Option<String>| {
            if let Some((_, existing_id)) = targets.iter_mut().find(|(existing, _)| existing == &p) {
                if existing_id.is_none() && id.is_some() {
                    *existing_id = id;
                }
            } else {
                targets.push((p, id));
            }
        };
        push(self.path.clone(), self.identity.as_deref().and_then(non_empty));
        push(self.layout.root.clone(), non_empty(&self.layout.root_id));
        push(self.layout.admin.clone(), non_empty(&self.layout.admin_id));
        push(self.layout.common.clone(), non_empty(&self.layout.common_id));
        if let Some(parent) = self.layout.admin.parent() {
            push(parent.to_path_buf(), None);
        }
        if let Some(opened) = opened {
            let mut cur = opened;
            loop {
                push(cur.to_path_buf(), None);
                if cur == self.layout.root {
                    break;
                }
                let Some(parent) = cur.parent() else { break };
                if !parent.starts_with(&self.layout.root) {
                    break;
                }
                cur = parent;
            }
        }
        targets
    }

    pub(crate) fn owns_path_live(&self, dir: &Path) -> bool {
        self.owns_path(dir)
    }

    fn layout_live_with(&self, source: Option<&Tree>) -> bool {
        if source.is_some_and(|s| self.layout.shares_common(&s.layout)) {
            self.layout.live_with_verified_common()
        } else {
            self.layout.live()
        }
    }

    /// `dir` (physical, possibly not yet existing) lies in this live checkout's project folder.
    /// Only `subagent-depth` (`ownership`) admits such subfolders, as the reference does.
    pub fn contains_live(&self, dir: &Path) -> bool {
        self.contains_live_with_source(dir, None)
    }

    pub(in crate::worktrees) fn contains_live_with_source(&self, dir: &Path, source: Option<&Tree>) -> bool {
        dir.starts_with(&self.path)
            && !self.nested_missing
            && self.projected_link.is_none()
            && self.identity.is_some()
            && self.layout_live_with(source)
            && self.link_live()
            && (self.identity_verified_by_root_layout()
                || crate::fs_util::directory_identity(&self.path).ok() == self.identity)
    }

    /// History search provenance (`query`/`ranked`): admits a sibling worktree whose projected
    /// subfolder symlinks into another verified worktree of the same repository or does not exist
    /// yet under its verified checkout, while keeping `contains_live`/`owns_path`/`direct_folder`
    /// strict for Git staging and mutations.
    pub(in crate::worktrees) fn contains_history(&self, dir: &Path) -> bool {
        self.contains_history_with_source(dir, None)
    }

    pub(in crate::worktrees) fn contains_history_with_source(&self, dir: &Path, source: Option<&Tree>) -> bool {
        self.contains_media_with_source(dir, source)
    }

    pub(in crate::worktrees) fn contains_media(&self, dir: &Path) -> bool {
        self.contains_media_with_source(dir, None)
    }

    pub(in crate::worktrees) fn contains_media_with_source(&self, dir: &Path, source: Option<&Tree>) -> bool {
        if let Some(link) = &self.projected_link {
            let (link_path, target, target_layout, target_id) = link.as_ref();
            return dir.starts_with(target)
                && self.layout_live_with(source)
                && if target_layout.shares_common(&self.layout) {
                    target_layout.live_with_verified_common()
                } else {
                    target_layout.live()
                }
                && crate::fs_util::paths::canonicalize(link_path).ok().as_ref() == Some(target)
                && crate::fs_util::directory_identity(target).ok().as_deref() == Some(target_id.as_str());
        }
        let project_missing = self.nested_missing
            || std::fs::symlink_metadata(&self.path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        // Exact prefix match prevents cross-workspace matches on case-sensitive NTFS when
        // projected `Projet` is absent while a distinct sibling `projet` exists.
        let within = dir.starts_with(&self.path) && (!project_missing || dir.starts_with(self.registered()));
        within
            && self.layout_live_with(source)
            && self.link_live()
            && if project_missing {
                std::fs::symlink_metadata(&self.path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            } else {
                self.identity_verified_by_root_layout()
                    || (self.identity.is_some() && crate::fs_util::directory_identity(&self.path).ok() == self.identity)
            }
    }

    pub(in crate::worktrees) fn contains_receipt_location(&self, dir: &Path) -> bool {
        self.contains_receipt_location_with_source(dir, None)
    }

    pub(in crate::worktrees) fn contains_receipt_location_with_source(
        &self,
        dir: &Path,
        source: Option<&Tree>,
    ) -> bool {
        crate::worktrees::ownership::within(&self.path, dir)
            && self.layout_live_with(source)
            && self.path.to_str().and_then(crate::worktrees::ownership::resolve_directory).as_deref()
                == Some(&self.path)
            && crate::worktrees::ownership::existing_directory(&self.path).is_some()
    }
}

#[cfg(unix)]
type AdminDirId = (u64, u64);
#[cfg(windows)]
type AdminDirId = u64;
#[cfg(not(any(unix, windows)))]
type AdminDirId = ();

fn admin_dir_id(meta: &std::fs::Metadata) -> AdminDirId {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        (meta.dev(), meta.ino())
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.creation_time()
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = meta;
    }
}

#[derive(Clone)]
pub(in crate::worktrees::inventory) struct WorktreesAdminSnapshot {
    dir: PathBuf,
    entries: Option<Vec<(std::ffi::OsString, Option<AdminDirId>)>>,
}

impl WorktreesAdminSnapshot {
    fn read_entries(dir: &Path) -> Option<Vec<(std::ffi::OsString, Option<AdminDirId>)>> {
        let iter = match std::fs::read_dir(dir) {
            Ok(iter) => iter,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Some(Vec::new()),
            Err(_) => return None,
        };
        let mut out = Vec::new();
        for entry in iter {
            let entry = entry.ok()?;
            let id = entry.metadata().ok().map(|meta| admin_dir_id(&meta));
            out.push((entry.file_name(), id));
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Some(out)
    }

    pub(in crate::worktrees::inventory) fn capture(common: &Path) -> Self {
        let dir = common.join("worktrees");
        let entries = Self::read_entries(&dir);
        Self { dir, entries }
    }

    pub(in crate::worktrees::inventory) fn empty(common: &Path) -> Self {
        Self { dir: common.join("worktrees"), entries: None }
    }

    fn changed(&self) -> bool {
        self.entries.as_ref().is_some_and(|expected| Self::read_entries(&self.dir).is_some_and(|cur| &cur != expected))
    }
}

#[derive(Clone)]
pub struct Catalogue {
    pub project: String,
    pub trees: Vec<Tree>,
    pub parent: PathBuf,
    pub main: PathBuf,
    pub(in crate::worktrees) observation: u64,
    by_path: HashMap<PathBuf, usize>,
    by_registered: HashMap<PathBuf, usize>,
    by_slug: HashMap<String, usize>,
    has_projected_link: bool,
    worktrees_admin: Option<WorktreesAdminSnapshot>,
}

impl Catalogue {
    pub(in crate::worktrees) fn new(
        project: String,
        trees: Vec<Tree>,
        parent: PathBuf,
        main: PathBuf,
        observation: u64,
    ) -> Self {
        let mut by_path = HashMap::with_capacity(trees.len());
        let mut by_registered = HashMap::with_capacity(trees.len());
        let mut by_slug = HashMap::with_capacity(trees.len());
        let mut has_projected_link = false;
        for (idx, tree) in trees.iter().enumerate() {
            by_path.entry(tree.path.clone()).or_insert(idx);
            by_registered.entry(tree.registered().to_path_buf()).or_insert(idx);
            by_slug.entry(tree.slug.clone()).or_insert(idx);
            if tree.projected_link.is_some() {
                has_projected_link = true;
            }
        }
        Self {
            project,
            trees,
            parent,
            main,
            observation,
            by_path,
            by_registered,
            by_slug,
            has_projected_link,
            worktrees_admin: None,
        }
    }

    pub(in crate::worktrees::inventory) fn with_worktrees_admin(mut self, snapshot: WorktreesAdminSnapshot) -> Self {
        self.worktrees_admin = Some(snapshot);
        self
    }

    pub(crate) fn worktrees_admin_changed(&self) -> bool {
        self.worktrees_admin.as_ref().is_some_and(WorktreesAdminSnapshot::changed)
    }

    pub(in crate::worktrees::inventory) fn cached_hit_valid(&self, opened: &Path, check_admin: bool) -> (bool, bool) {
        let live = self.root_live_for(opened);
        (live, live && check_admin && self.worktrees_admin_changed())
    }

    pub fn get(&self, slug: &str) -> Result<&Tree, Error> {
        self.by_slug.get(slug).map(|&idx| &self.trees[idx]).ok_or_else(missing)
    }

    pub fn by_directory(&self, dir: &str) -> Option<&Tree> {
        let path = physical_git(Path::new(""), &self.main, dir)?;
        self.by_canonical_directory(&path)
    }

    pub(in crate::worktrees) fn by_canonical_directory(&self, canonical_path: &Path) -> Option<&Tree> {
        let &idx = self.by_path.get(canonical_path)?;
        let tree = &self.trees[idx];
        tree.owns_path(canonical_path).then_some(tree)
    }

    /// Classifies an already-canonicalized directory path against this catalogue, optionally
    /// reusing an already-verified common Git directory from the same blocking pass.
    /// `dir_already_canonical` may only be `true` when `canonical_path` was canonicalized
    /// in the same synchronous blocking pass without an intervening `.await`.
    pub(crate) fn classify_canonical_directory(
        &self,
        canonical_path: &Path,
        verified_common: Option<&Physical>,
        dir_already_canonical: bool,
    ) -> Result<Option<&Tree>, ()> {
        let Some(&idx) = self.by_path.get(canonical_path) else {
            return Ok(None);
        };
        let tree = &self.trees[idx];
        if tree.owns_path_with_common(canonical_path, verified_common, dir_already_canonical) {
            Ok(Some(tree))
        } else {
            Err(())
        }
    }

    /// Classifies `dir` against this catalogue, separating a confirmed inventory miss (`Ok(None)`)
    /// from a registered tree whose live physical/identity/Git-layout check failed (`Err(())`).
    #[cfg(test)]
    pub(crate) fn classify_directory(&self, dir: &str) -> Result<Option<&Tree>, ()> {
        let dir = crate::fs_util::paths::normalize_git_output(dir);
        if !crate::fs_util::paths::admits_for(Path::new(""), &self.main, dir.as_ref()) {
            return Ok(None);
        }
        let Ok(dir) = crate::bench::checked_fixture_path(Path::new(dir.as_ref())) else { return Ok(None) };
        let path = match crate::fs_util::paths::canonicalize(dir) {
            Ok(p) if p.is_dir() => p,
            Ok(_) => return Ok(None),
            Err(err) if matches!(err.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => {
                return Ok(None);
            }
            Err(_) => return Err(()),
        };
        self.classify_canonical_directory(&path, None, true)
    }

    pub(crate) fn root_layout(&self) -> Option<&Physical> {
        self.get("root").ok().map(|root| &root.layout)
    }

    pub(crate) fn root_is_opened(&self, opened: &Path) -> bool {
        self.root_layout().is_some_and(|layout| layout.root == opened)
    }

    pub(crate) fn root_common_live(&self) -> Option<&Physical> {
        self.root_layout().filter(|layout| layout.live_common())
    }

    pub fn by_registered(&self, dir: &str) -> Option<&Tree> {
        let path = physical_git(Path::new(""), &self.main, dir)?;
        let tree = self.registered_projection(&path)?;
        tree.layout.live().then_some(tree)
    }

    pub(super) fn registered_projection(&self, path: &Path) -> Option<&Tree> {
        self.by_registered.get(path).map(|&idx| &self.trees[idx])
    }

    /// Finds the deepest tree containing `path` matching `pred` in O(path depth) using the
    /// directory index when no tree uses a `projected_link` and paths are unique.
    pub(in crate::worktrees) fn deepest_containing(
        &self,
        path: &Path,
        include_projected_links: bool,
        pred: impl Fn(&Tree) -> bool,
    ) -> Option<&Tree> {
        if !(include_projected_links && self.has_projected_link) && self.by_path.len() == self.trees.len() {
            for ancestor in path.ancestors() {
                if let Some(&idx) = self.by_path.get(ancestor) {
                    let tree = &self.trees[idx];
                    if pred(tree) {
                        return Some(tree);
                    }
                }
            }
            return None;
        }
        self.trees.iter().filter(|tree| pred(tree)).max_by_key(|tree| {
            if include_projected_links { tree.media_path_len() } else { tree.path.as_os_str().len() }
        })
    }

    pub fn response(&self) -> Value {
        json!({"isGitRepo":true,"defaultDirectory":self.parent,"worktrees":self.trees.iter().map(Tree::public).collect::<Vec<_>>()})
    }

    pub(super) fn same_authority(&self, other: &Self) -> bool {
        self.project == other.project && self.main == other.main && self.trees == other.trees
    }

    pub(in crate::worktrees) fn same_snapshot(&self, other: &Self) -> bool {
        self.project == other.project
            && self.parent == other.parent
            && self.trees.len() == other.trees.len()
            && self.trees.iter().zip(&other.trees).all(|(a, b)| {
                a.slug == b.slug
                    && a.path == b.path
                    && a.layout.root == b.layout.root
                    && a.service == b.service
                    && a.service_root == b.service_root
                    && a.branch == b.branch
                    && a.head == b.head
                    && a.removable == b.removable
                    && a.nested_missing == b.nested_missing
            })
    }

    /// Re-verifies locally (no Git subprocess) that the workspace root checkout still matches
    /// the cached layout and ancestor markers.
    pub(crate) fn root_live_for(&self, opened: &Path) -> bool {
        self.get("root").is_ok_and(|root| root.layout.live_for(opened))
    }

    /// Re-verifies locally (no Git subprocess) that both the workspace root checkout and its
    /// main checkout still match the cached layout and ancestor markers.
    pub(crate) fn root_and_main_live_for(&self, opened: &Path) -> bool {
        let Ok(root) = self.get("root") else {
            return false;
        };
        let Some(main) = self.registered_projection(&self.main) else {
            return false;
        };
        root.layout.live_with_main_for(opened, &main.layout)
    }
}

pub fn scope(mut w: Workspace, tree: &Tree) -> Workspace {
    w.path = tree.path.clone();
    w.location = json!({"directory":tree.service});
    w
}

#[cfg(test)]
mod tests {
    use super::super::layout::checkout;
    use super::*;

    #[tokio::test]
    async fn catalogue_index_matches_linear_lookup_for_root_nested_and_external_worktrees() {
        let _serial = crate::git::test_git_serial().await;
        let top = crate::shared::test_dir("catalogue-index-parity");
        let main_dir = top.join("repo");
        let nested_wt = main_dir.join(".codenomad").join("worktrees").join("nested-a");
        let external_wt = top.join("external-wt");
        let foreign_dir = top.join("foreign");
        std::fs::create_dir_all(&main_dir).unwrap();
        std::fs::create_dir_all(&foreign_dir).unwrap();
        for args in [
            &["init", "-q"][..],
            &["-c", "user.name=Fixture", "-c", "user.email=fixture@invalid", "commit", "-qm", "init", "--allow-empty"],
            &["worktree", "add", "--quiet", "--detach", nested_wt.to_str().unwrap(), "HEAD"],
            &["worktree", "add", "--quiet", "--detach", external_wt.to_str().unwrap(), "HEAD"],
        ] {
            let out = crate::git::command(&main_dir, args).output().await.unwrap();
            assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        }

        let main_canon = crate::fs_util::paths::canonicalize(&main_dir).unwrap();
        let nested_canon = crate::fs_util::paths::canonicalize(&nested_wt).unwrap();
        let external_canon = crate::fs_util::paths::canonicalize(&external_wt).unwrap();
        let foreign_canon = crate::fs_util::paths::canonicalize(&foreign_dir).unwrap();
        let nested_sub = nested_canon.join("packages").join("app");
        let main_sub = main_canon.join("src");
        std::fs::create_dir_all(&nested_sub).unwrap();
        std::fs::create_dir_all(&main_sub).unwrap();

        let make_tree = |slug: &str, path: PathBuf, layout: Physical| Tree {
            service: path.to_string_lossy().into_owned(),
            service_root: layout.root.to_string_lossy().into_owned(),
            slug: slug.into(),
            branch: None,
            head: None,
            nested_missing: false,
            removable: slug != "root",
            identity: Some(crate::fs_util::directory_identity(&path).unwrap()),
            path,
            layout,
            projected_link: None,
        };
        let root_tree = make_tree("root", main_canon.clone(), checkout(&main_canon).await.unwrap());
        let nested_tree = make_tree("worktree-nested", nested_canon.clone(), checkout(&nested_canon).await.unwrap());
        let external_tree =
            make_tree("worktree-external", external_canon.clone(), checkout(&external_canon).await.unwrap());
        let cat = Catalogue::new(
            "prj_idx".into(),
            vec![root_tree, nested_tree, external_tree],
            main_canon.join(".codenomad/worktrees"),
            main_canon.clone(),
            1,
        );

        for slug in ["root", "worktree-nested", "worktree-external"] {
            let linear = cat.trees.iter().find(|t| t.slug == slug);
            assert_eq!(cat.get(slug).ok(), linear);
        }
        assert!(cat.get("worktree-missing").is_err());

        for dir in [&main_canon, &nested_canon, &external_canon, &foreign_canon, &nested_sub] {
            let dir_str = dir.to_string_lossy();
            let linear_dir = physical_git(Path::new(""), &main_canon, &dir_str)
                .and_then(|p| cat.trees.iter().find(|t| t.owns_path(&p)));
            let linear_reg = physical_git(Path::new(""), &main_canon, &dir_str)
                .and_then(|p| cat.trees.iter().find(|t| t.registered() == p && t.layout.live()));
            assert_eq!(cat.by_directory(&dir_str), linear_dir, "by_directory parity for {dir_str}");
            assert_eq!(cat.by_registered(&dir_str), linear_reg, "by_registered parity for {dir_str}");
            assert_eq!(cat.classify_directory(&dir_str).unwrap(), linear_dir, "classify parity for {dir_str}");
        }

        // Deepest containing lookup must choose the nested worktree over the enclosing root checkout.
        let nested_hit = cat.deepest_containing(&nested_sub, true, |t| t.contains_media(&nested_sub));
        assert_eq!(nested_hit.map(|t| t.slug.as_str()), Some("worktree-nested"));
        let main_hit = cat.deepest_containing(&main_sub, true, |t| t.contains_media(&main_sub));
        assert_eq!(main_hit.map(|t| t.slug.as_str()), Some("root"));
        let ext_hit = cat.deepest_containing(&external_canon, true, |t| t.contains_media(&external_canon));
        assert_eq!(ext_hit.map(|t| t.slug.as_str()), Some("worktree-external"));
        assert!(cat.deepest_containing(&foreign_canon, true, |t| t.contains_media(&foreign_canon)).is_none());

        let _ = std::fs::remove_dir_all(&top);
    }
}
