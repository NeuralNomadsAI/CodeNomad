//! Resolve the existing prefix before comparing paths: a junction can change
//! the depth of a missing namespace or redirect just its presence directory.
use super::{FEATURES, artifact};
use crate::fs_util::paths;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

fn local_target(text: &str) -> bool {
    // Windows keeps the verbatim prefix on long canonical paths. Ignore it only
    // for validation, keeping the exact physical spelling for identity checks.
    #[cfg(windows)]
    if let Some(disk) = text.strip_prefix(r"\\?\") {
        return paths::local_absolute(disk)
            && !disk.split('\\').any(|name| name.ends_with(['.', ' ']))
            && !disk.contains(|c| matches!(c, '\0'..='\x1f' | '<' | '>' | '"' | '/' | '|' | '?' | '*'));
    }
    paths::local_absolute(text)
}

fn physical(path: &Path) -> io::Result<PathBuf> {
    crate::bench::checked_fixture_path(path)?;
    paths::canonical_or_ancestor(path)
        .filter(|target| target.to_str().is_some_and(local_target))
        .ok_or_else(|| io::Error::other("Cannot resolve plugin storage directory"))
}

fn identity(path: &Path) -> io::Result<artifact::Identity> {
    artifact::directory_identity(path).ok_or_else(|| io::Error::other("Invalid plugin storage directory"))
}

pub(super) struct Discovery(PathBuf);

impl Discovery {
    pub(super) fn new(config: &Path) -> io::Result<Self> {
        let root = physical(config)?;
        if root.parent().is_none() {
            return Err(io::Error::other("OpenCode discovery root has no unwatched parent"));
        }
        Ok(Self(root))
    }

    fn watches_physical(&self, path: &Path) -> io::Result<bool> {
        let Some(depth) = path.components().count().checked_sub(self.0.components().count()) else {
            return Ok(false);
        };
        for (root, ancestor) in self.0.ancestors().zip(path.ancestors().skip(depth)) {
            if root == ancestor {
                return Ok(true);
            }
            match (root.try_exists()?, ancestor.try_exists()?) {
                (true, true) => return Ok(identity(root)? == identity(ancestor)?),
                (false, false) => {
                    // Only missing components need a conservative case comparison.
                    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_uppercase());
                    if name(root) != name(ancestor) {
                        return Ok(false);
                    }
                }
                _ => return Ok(false),
            }
        }
        Err(io::Error::other("Missing plugin storage ancestor"))
    }

    pub(super) fn reusable(&self, directory: &Path) -> io::Result<bool> {
        for feature in FEATURES {
            let sibling = directory.with_file_name(feature);
            for path in [&sibling, &sibling.join("presence")] {
                if self.watches_physical(&physical(path)?)? {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    pub(super) fn outside(&self, directory: &Path) -> io::Result<PathBuf> {
        let path = physical(directory)?;
        if self.watches_physical(&path)? {
            return Err(io::Error::other("OpenCode plugin storage must stay outside the discovery root"));
        }
        Ok(path)
    }

    pub(super) fn feature_identity(&self, directory: &Path) -> io::Result<artifact::Identity> {
        identity(&self.outside(directory)?)
    }
}

impl super::Installed {
    /// Only `presence` may be recreated. The feature directory must still identify
    /// the same installation, and readiness requires a plain presence directory.
    pub(in crate::bundled_plugins) fn check_presence(&self, restore: bool) -> io::Result<()> {
        let presence = self.lease.parent().expect("lease directory");
        let directory = presence.parent().expect("feature directory");
        crate::bench::checked_fixture_path(presence)?;
        let config = self.entry.ancestors().nth(2).expect("discovery root");
        if Discovery::new(config)?.feature_identity(directory)? != self.storage_id {
            return Err(io::Error::other("Plugin storage directory changed"));
        }
        match fs::symlink_metadata(presence) {
            Err(e) if restore && e.kind() == io::ErrorKind::NotFound => match fs::create_dir(presence) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                result => result?,
            },
            Err(e) => return Err(e),
            Ok(_) => {}
        }
        identity(presence)?;
        Ok(())
    }
}
