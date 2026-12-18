//! Directory classification and revalidation for pending-request snapshot batches.

use std::{
    io,
    path::{Path, PathBuf},
};

use crate::{
    App, Workspace,
    worktrees::{fence, ownership},
};

/// Where one submitted directory stands before the native read (`pending-requests.ts`).
pub(super) enum Candidate {
    /// Owned: its service directory, deletion-fence key and, off the root, its Git common directory.
    Owned {
        directory: String,
        fence: String,
        common: Option<PathBuf>,
    },
    /// Optional history whose host directory is absent, owned by `fence` (its own or an ancestor's).
    Missing {
        directory: Option<String>,
        fence: String,
        ancestor: bool,
    },
    /// Optional history proven outside the project.
    Outside {
        proof: String,
    },
    Error(&'static str),
}

/// `missingHost`: only a path that does not exist at all.
fn missing(path: &str) -> bool {
    std::fs::symlink_metadata(path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
}
fn real(path: &Path) -> Option<PathBuf> {
    crate::fs_util::paths::canonicalize(path).ok()
}

pub(super) struct Batch<'a> {
    pub(super) app: &'a App,
    pub(super) workspace: &'a Workspace,
    pub(super) root: String,
    pub(super) common: tokio::sync::OnceCell<Option<PathBuf>>,
}
impl Batch<'_> {
    async fn workspace_common(&self) -> Option<PathBuf> {
        self.common.get_or_init(|| ownership::common_directory(&self.workspace.path)).await.clone()
    }
    /// `outsideHistory`: an absent direct child of a canonical folder outside the checkout,
    /// or an existing folder of another repository.
    async fn outside(&self, candidate: &str) -> Result<Option<String>, ()> {
        if !crate::fs_util::paths::admits_for(&self.app.scope, &self.workspace.path, candidate)
            || crate::bench::checked_fixture_path(Path::new(candidate)).is_err()
        {
            return Ok(None);
        }
        if missing(candidate) {
            let root = real(&self.workspace.path).ok_or(())?;
            if ownership::within(&root, Path::new(candidate)) {
                return Ok(None);
            }
            let parent = Path::new(candidate).parent().ok_or(())?;
            return Ok((real(parent).as_deref() == Some(parent))
                .then(|| format!("missing\0{candidate}\0{}", parent.display())));
        }
        let common = ownership::common_directory(Path::new(candidate)).await.ok_or(())?;
        if Some(&common) == self.workspace_common().await.as_ref() {
            return Ok(None);
        }
        Ok(Some(format!("foreign\0{}\0{}", real(Path::new(candidate)).ok_or(())?.display(), common.display())))
    }
    /// `ownedMissingAncestor`: the nearest existing ancestor, owned canonically and of this repository.
    async fn owned_ancestor(&self, candidate: &str) -> Option<String> {
        let mut ancestor = PathBuf::from(candidate);
        for _ in 0..64 {
            crate::bench::checked_fixture_path(&ancestor).ok()?;
            if !missing(&ancestor.to_string_lossy()) {
                let owned =
                    ownership::resolve_registered(self.app, self.workspace, &ancestor.to_string_lossy()).await?;
                let fence = fence::identity(&owned.checkout);
                let common = self.workspace_common().await?;
                if fence::is_blocked(&fence)
                    || !real(&ancestor).is_some_and(|dir| Some(dir) == real(Path::new(&owned.directory)))
                    || ownership::common_directory(&ancestor).await.as_ref() != Some(&common)
                {
                    return None;
                }
                return Some(fence);
            }
            ancestor = ancestor.parent()?.to_path_buf();
        }
        None
    }
    pub(super) async fn classify(&self, candidate: &str, optional: bool) -> Candidate {
        if !crate::fs_util::paths::admits_for(&self.app.scope, &self.workspace.path, candidate)
            || crate::bench::checked_fixture_path(Path::new(candidate)).is_err()
        {
            return Candidate::Error(if optional { "unverified" } else { "not-owned" });
        }
        let Some(owned) = ownership::resolve_registered(self.app, self.workspace, candidate).await else {
            if !optional {
                return Candidate::Error("not-owned");
            }
            let ancestor = if Path::new(candidate).is_absolute() && missing(candidate) {
                self.owned_ancestor(candidate).await
            } else {
                None
            };
            return match ancestor {
                Some(fence) => Candidate::Missing { directory: None, fence, ancestor: true },
                None => match self.outside(candidate).await {
                    Ok(Some(proof)) => Candidate::Outside { proof },
                    Ok(None) if !missing(candidate) => Candidate::Error("not-owned"),
                    _ => Candidate::Error("unverified"),
                },
            };
        };
        let fence = fence::identity(&owned.checkout);
        if fence::is_blocked(&fence) {
            return Candidate::Error("deleting");
        }
        let root = owned.directory == self.root;
        if !root && missing(&owned.directory) {
            return match optional {
                true => Candidate::Missing { directory: Some(owned.directory), fence, ancestor: false },
                false => Candidate::Error("missing"),
            };
        }
        let common = if root { None } else { ownership::common_directory(Path::new(&owned.directory)).await };
        if !root && common.is_none() {
            return Candidate::Error("unverified");
        }
        Candidate::Owned { directory: owned.directory, fence, common }
    }
    /// `revalidateCandidates`: each admitted or excluded directory still stands as it was read.
    pub(super) async fn still(&self, submitted: &str, candidate: &Candidate) -> bool {
        if crate::bench::checked_fixture_path(Path::new(submitted)).is_err() {
            return false;
        }
        let owned = || ownership::resolve_registered(self.app, self.workspace, submitted);
        match candidate {
            Candidate::Owned { directory, fence, common } => {
                !fence::is_blocked(fence)
                    && owned()
                        .await
                        .is_some_and(|o| &o.directory == directory && fence::identity(&o.checkout) == *fence)
                    && (*directory == self.root || ownership::common_directory(Path::new(directory)).await == *common)
            }
            Candidate::Missing { directory, fence, ancestor } => {
                !fence::is_blocked(fence)
                    && match (owned().await, directory) {
                        (None, None) => true,
                        (Some(o), Some(d)) => &o.directory == d && fence::identity(&o.checkout) == *fence,
                        _ => false,
                    }
                    && missing(directory.as_deref().unwrap_or(submitted))
                    && (!ancestor || self.owned_ancestor(submitted).await.as_ref() == Some(fence))
            }
            Candidate::Outside { proof } => {
                owned().await.is_none() && self.outside(submitted).await.ok().flatten().as_ref() == Some(proof)
            }
            Candidate::Error(_) => true,
        }
    }
    pub(super) fn deleting(candidate: &Candidate) -> bool {
        Self::fence(candidate).is_some_and(fence::is_blocked)
    }
    pub(super) fn fence(candidate: &Candidate) -> Option<&str> {
        match candidate {
            Candidate::Owned { fence, .. } | Candidate::Missing { fence, .. } => Some(fence),
            _ => None,
        }
    }
}
