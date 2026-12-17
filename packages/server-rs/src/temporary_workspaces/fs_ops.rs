//! Handle-anchored directory and file operations for temporary workspaces.
//!
//! Every create, inspect, enumerate, read, atomic replace and delete runs strictly relative to
//! already-open `cap_std::fs::Dir` handles using kernel handle-relative syscalls (`openat` /
//! `mkdirat` / `unlinkat` / `renameat` on Unix; `NtCreateFile` / `NtSetInformationFile` /
//! `GetFileInformationByHandleEx` / `SetFileInformationByHandle` on Windows), without following
//! symlinks or Windows reparse points and without path-reconstructing `cap_std` fallbacks.
mod root;
mod tree;
#[cfg(not(windows))]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(not(windows))]
use unix as sys;
#[cfg(windows)]
use windows as sys;

pub(super) use root::{ensure_verified_root, open_verified_scope};
pub(super) use sys::{
    create_dir_anchored, delete_entry_anchored, dir_identity, open_dir_nofollow, read_file_anchored,
    verify_open_root_handle, write_file_atomic_anchored,
};
pub(super) use tree::{
    ensure_same_mount, is_dir_empty_anchored, is_not_physical_dir, remove_dir_all_anchored, verify_tree_same_mount,
};

/// Physical directory identity (`(volume_serial, file_index)` on Windows, `(st_dev, st_ino)` on
/// Unix) captured from an already-open directory handle so replacing a temporary folder at the same
/// path with a different directory is refused before deletion.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct DirIdentity {
    pub(super) dev: u64,
    pub(super) ino: u64,
}
