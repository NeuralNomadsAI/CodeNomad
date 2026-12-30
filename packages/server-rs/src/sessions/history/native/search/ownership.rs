//! `history-ranked-ownership.ts`: which stored session directories belong to the searched
//! checkout. Anything Git discovery cannot settle gets no answer.
use super::super::project::ReadError;
use crate::worktrees::ownership::strict_discover_common_directory;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

const MAX_DIRECTORIES: usize = 600;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Verdict {
    Owned,
    Foreign,
    Unknown,
    Limit,
}

struct Root {
    directory: PathBuf,
    common: Option<PathBuf>,
    stamp: String,
}

pub(super) struct Ownership {
    path: String,
    root: Root,
    cache: HashMap<String, Verdict>,
    replaced: bool,
}

const DOUBT: ReadError = ReadError::Fallback("search_ownership");

fn common(directory: &Path) -> Result<Option<PathBuf>, ReadError> {
    strict_discover_common_directory(directory).map_err(|_| DOUBT)
}

fn read_root(path: &str) -> Result<Root, ReadError> {
    // The isolated launcher verifies its ceiling at startup. Strict Git discovery still observes it.
    if std::env::var_os("GIT_CEILING_DIRECTORIES").is_some() && !crate::bench::isolated_opencode() {
        return Err(DOUBT);
    }
    let identity = |path: &Path| crate::fs_util::directory_identity(path).map_err(|_| DOUBT);
    let directory = crate::fs_util::paths::canonicalize(Path::new(path)).map_err(|_| DOUBT)?;
    let common = common(&directory)?;
    let common_identity = common.as_deref().map(identity).transpose()?;
    let stamp = format!("{directory:?} {} {common:?} {common_identity:?}", identity(&directory)?);
    Ok(Root { directory, common, stamp })
}

impl Ownership {
    pub(super) fn new(path: &str) -> Result<Self, ReadError> {
        Ok(Self { path: path.to_owned(), root: read_root(path)?, cache: HashMap::new(), replaced: false })
    }

    /// Rereads the searched directory; false once it names another checkout.
    pub(super) fn root_current(&mut self) -> Result<bool, ReadError> {
        self.replaced |= read_root(&self.path)?.stamp != self.root.stamp;
        Ok(!self.replaced)
    }

    pub(super) fn of(&mut self, directory: &str, fresh: bool) -> Result<Verdict, ReadError> {
        if self.replaced || (fresh && !self.root_current()?) {
            return Ok(Verdict::Unknown);
        }
        let cached = self.cache.get(directory).copied();
        if cached.is_none() && self.cache.len() == MAX_DIRECTORIES {
            return Ok(Verdict::Limit);
        }
        if let Some(verdict) = cached.filter(|_| !fresh) {
            return Ok(verdict);
        }
        let verdict = self.read(directory)?;
        if let Some(slot) = self.cache.get_mut(directory) {
            *slot = verdict;
        } else {
            self.cache.insert(directory.to_owned(), verdict);
        }
        Ok(verdict)
    }

    fn read(&self, directory: &str) -> Result<Verdict, ReadError> {
        let physical = match crate::fs_util::paths::canonicalize(Path::new(directory)) {
            Ok(physical) => physical,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Verdict::Unknown),
            Err(_) => return Err(DOUBT),
        };
        if !physical.is_dir() {
            return Ok(Verdict::Unknown);
        }
        Ok(match &self.root.common {
            Some(root) => match common(&physical)? {
                None => Verdict::Unknown,
                Some(found) if found == *root => Verdict::Owned,
                Some(_) => Verdict::Foreign,
            },
            None if !physical.starts_with(&self.root.directory) || common(&physical)?.is_some() => Verdict::Foreign,
            None => Verdict::Owned,
        })
    }
}
