use super::layout::Physical;
use crate::worktrees::linked::{missing, physical};
use crate::{Error, Workspace};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Hash, PartialEq)]
pub struct Tree {
    pub path: PathBuf,
    pub service: String,
    pub slug: String,
    pub(in crate::worktrees) branch: Option<String>,
    pub(in crate::worktrees) head: Option<String>,
    pub(in crate::worktrees) locked: bool,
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
            locked: false,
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

    pub fn registered(&self) -> &Path {
        &self.layout.root
    }

    pub(crate) fn same_physical_checkout(&self, other: &Self) -> bool {
        self.layout.root == other.layout.root
            && self.layout.root_id == other.layout.root_id
            && self.layout.admin == other.layout.admin
            && self.layout.admin_id == other.layout.admin_id
            && self.layout.common == other.layout.common
            && self.layout.common_id == other.layout.common_id
    }

    pub(in crate::worktrees) fn target_root(&self) -> &Path {
        self.projected_link.as_ref().map_or(&self.layout.root, |link| link.2.root.as_path())
    }

    pub(in crate::worktrees) fn media_path_len(&self) -> usize {
        self.projected_link.as_ref().map_or(&self.path, |link| &link.1).as_os_str().len()
    }

    fn link_live(&self) -> bool {
        self.projected_link.as_ref().is_none_or(|link| dunce::canonicalize(&link.0).ok().as_ref() == Some(&link.1))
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
        self.path == dir
            && !self.nested_missing
            && self.projected_link.is_none()
            && self.identity.is_some()
            && self.layout.live()
            && self.link_live()
            && crate::files::directory_identity(dir).ok() == self.identity
    }

    pub(crate) fn live_for(&self, opened: &Path) -> bool {
        self.layout.live_for(opened)
    }

    /// Every checkout and Git administration directory verified by `live` / `live_for` so a
    /// publication guard can watch both `.git` markers and worktree admin files (`gitdir`,
    /// `commondir`, `HEAD`, `config`, `config.worktree`).
    pub(crate) fn watch_paths(&self, opened: Option<&Path>) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        let mut push = |p: PathBuf| {
            if !paths.iter().any(|existing| existing == &p) {
                paths.push(p);
            }
        };
        push(self.path.clone());
        push(self.layout.root.clone());
        push(self.layout.admin.clone());
        push(self.layout.common.clone());
        if let Some(parent) = self.layout.admin.parent() {
            push(parent.to_path_buf());
        }
        if let Some(opened) = opened {
            let mut cur = opened;
            loop {
                push(cur.to_path_buf());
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
        paths
    }

    pub(crate) fn owns_path_live(&self, dir: &Path) -> bool {
        self.owns_path(dir)
    }

    /// `dir` (physical, possibly not yet existing) lies in this live checkout's project folder.
    /// Only `subagent-depth` (`ownership`) admits such subfolders, as the reference does.
    pub fn contains_live(&self, dir: &Path) -> bool {
        dir.starts_with(&self.path)
            && !self.nested_missing
            && self.projected_link.is_none()
            && self.identity.is_some()
            && self.layout.live()
            && self.link_live()
            && crate::files::directory_identity(&self.path).ok() == self.identity
    }

    /// History search provenance (`query`/`ranked`): admits a sibling worktree whose projected
    /// subfolder symlinks into another verified worktree of the same repository or does not exist
    /// yet under its verified checkout, while keeping `contains_live`/`owns_path`/`direct_folder`
    /// strict for Git staging and mutations.
    pub(in crate::worktrees) fn contains_history(&self, dir: &Path) -> bool {
        self.contains_media(dir)
    }

    pub(in crate::worktrees) fn contains_media(&self, dir: &Path) -> bool {
        if let Some(link) = &self.projected_link {
            let (link_path, target, target_layout, target_id) = link.as_ref();
            return dir.starts_with(target)
                && self.layout.live()
                && target_layout.live()
                && dunce::canonicalize(link_path).ok().as_ref() == Some(target)
                && crate::files::directory_identity(target).ok().as_deref() == Some(target_id.as_str());
        }
        let project_missing = self.nested_missing
            || std::fs::symlink_metadata(&self.path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        // Exact prefix match prevents cross-workspace matches on case-sensitive NTFS when
        // projected `Projet` is absent while a distinct sibling `projet` exists.
        let within = dir.starts_with(&self.path) && (!project_missing || dir.starts_with(self.registered()));
        within
            && self.layout.live()
            && self.link_live()
            && if project_missing {
                std::fs::symlink_metadata(&self.path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            } else {
                self.identity.is_some() && crate::files::directory_identity(&self.path).ok() == self.identity
            }
    }

    pub(in crate::worktrees) fn contains_receipt_location(&self, dir: &Path) -> bool {
        crate::worktrees::ownership::within(&self.path, dir)
            && self.layout.live()
            && self.path.to_str().and_then(crate::worktrees::ownership::resolve_directory).as_deref()
                == Some(&self.path)
            && crate::worktrees::ownership::existing_directory(&self.path).is_some()
    }
}

#[derive(Clone)]
pub struct Catalogue {
    pub project: String,
    pub trees: Vec<Tree>,
    pub parent: PathBuf,
    pub main: PathBuf,
    pub(in crate::worktrees) observation: u64,
}

impl Catalogue {
    pub fn get(&self, slug: &str) -> Result<&Tree, Error> {
        self.trees.iter().find(|t| t.slug == slug).ok_or_else(missing)
    }

    pub fn by_directory(&self, dir: &str) -> Option<&Tree> {
        let path = physical(dir)?;
        self.trees.iter().find(|t| t.owns_path(&path))
    }

    /// Classifies `dir` against this catalogue, separating a confirmed inventory miss (`Ok(None)`)
    /// from a registered tree whose live physical/identity/Git-layout check failed (`Err(())`).
    pub(crate) fn classify_directory(&self, dir: &str) -> Result<Option<&Tree>, ()> {
        let path = match dunce::canonicalize(dir) {
            Ok(p) if p.is_dir() => p,
            Ok(_) => return Ok(None),
            Err(err) if matches!(err.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => {
                return Ok(None);
            }
            Err(_) => return Err(()),
        };
        let Some(tree) = self.trees.iter().find(|t| t.path == path) else {
            return Ok(None);
        };
        if tree.owns_path(&path) { Ok(Some(tree)) } else { Err(()) }
    }

    pub fn by_registered(&self, dir: &str) -> Option<&Tree> {
        let path = physical(dir)?;
        self.trees.iter().find(|t| t.registered() == path && t.layout.live())
    }

    pub fn response(&self) -> Value {
        json!({"isGitRepo":true,"defaultDirectory":self.parent,"worktrees":self.trees.iter().map(Tree::public).collect::<Vec<_>>()})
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
}

pub fn scope(mut w: Workspace, tree: &Tree) -> Workspace {
    w.path = tree.path.clone();
    w.location = json!({"directory":tree.service});
    w
}
