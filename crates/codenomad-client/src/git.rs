//! Display reads and explicit mutations for CodeNomad's owned Git checkouts.
use std::{collections::HashSet, fmt};

mod diffs;
mod mutations;
mod reads;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
mod wire;
mod worktrees;

pub(crate) use wire::exact_path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Repository {
    Git,
    Uninitialized,
    NoGit,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Worktree {
    pub slug: String,
    pub label: Option<String>,
    pub directory: String,
    pub service_directory: Option<String>,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub missing: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Worktrees {
    pub repository: Repository,
    pub trees: Vec<Worktree>,
    pub default_directory: Option<String>,
    pub non_removable: HashSet<String>,
}

impl Worktrees {
    pub fn removable(&self) -> impl Iterator<Item = &Worktree> {
        self.trees.iter().filter(|tree| {
            self.repository == Repository::Git
                && tree.slug != "root"
                && !self.non_removable.contains(&tree.slug)
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Section {
    Staged,
    Unstaged,
}

impl Section {
    pub fn key(self) -> &'static str {
        match self {
            Self::Staged => "staged",
            Self::Unstaged => "unstaged",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub kind: String,
    pub additions: u64,
    pub deletions: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub path: String,
    pub original_path: Option<String>,
    pub staged: Option<Change>,
    pub unstaged: Option<Change>,
    pub whitespace_only: bool,
}

#[derive(Debug)]
pub struct StatusInventory {
    pub rows: Vec<Status>,
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    pub id: String,
    pub subject: String,
    pub author: String,
    pub date: String,
    pub refs: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    pub head: Option<String>,
    pub commits: Vec<Commit>,
    pub has_more: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitFile {
    pub path: String,
    pub original_path: Option<String>,
    pub kind: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Details {
    pub id: String,
    pub message: String,
    pub files: Vec<CommitFile>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Diff {
    Text {
        before: String,
        after: String,
    },
    Image {
        mime: String,
        before: Option<Vec<u8>>,
        after: Option<Vec<u8>>,
    },
    Binary,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitError {
    CheckoutUnavailable,
    UnconfirmedMutation,
    OversizedContent,
    UnsupportedImageType,
    InvalidRequest,
    UnexpectedResponse,
}

impl fmt::Display for GitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::CheckoutUnavailable => "git_checkout_unavailable",
            Self::UnconfirmedMutation => "git_unconfirmed_mutation",
            Self::OversizedContent => "git_oversized_content",
            Self::UnsupportedImageType => "git_unsupported_image_type",
            Self::InvalidRequest => "git_invalid_request",
            Self::UnexpectedResponse => "git_unexpected_response",
        })
    }
}
impl std::error::Error for GitError {}

#[derive(Debug)]
pub struct Refusal {
    pub status: u16,
    pub code: Option<String>,
    message: Option<String>,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(message) = self.message() {
            f.write_str(message)
        } else {
            write!(f, "HTTP {}", self.status)
        }
    }
}
impl std::error::Error for Refusal {}

impl Refusal {
    pub fn new(status: u16, code: Option<String>, message: Option<String>) -> Self {
        Self {
            status,
            code,
            message: message
                .map(|m| m.trim().to_owned())
                .filter(|m| !m.is_empty()),
        }
    }

    pub fn message(&self) -> Option<&str> {
        self.message
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
    }

    pub fn placement_answered(&self) -> bool {
        (400..500).contains(&self.status) && self.status != 408 && self.message().is_some()
    }
}
