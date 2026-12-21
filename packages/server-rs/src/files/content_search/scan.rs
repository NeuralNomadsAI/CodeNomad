//! Physically confined, budgeted DFS scanner for workspace file content search.
use super::matcher::{ContentMatch, LineIter, Matcher, ScanScratch};
use crate::fs_util::{
    check_component,
    ignore::{Decision, IgnoreLayer},
    links, paths,
};
use serde::Serialize;
use std::{
    collections::HashSet,
    fs,
    io::Read,
    path::{Path, PathBuf},
    rc::Rc,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

pub(super) const MAX_FILE_BYTES: usize = crate::fs_util::MAX;
pub(super) const MAX_SCANNED_FILES: usize = 10_000;
pub(super) const MAX_SCANNED_BYTES: usize = 64 * 1024 * 1024;
pub(super) const MAX_VISITED_DIRS: usize = 5_000;
pub(super) const MAX_SCAN_DURATION: Duration = Duration::from_secs(5);
pub(super) const MAX_RESPONSE_BYTES: usize = 512 * 1024;

const VCS_DIRECTORIES: [&str; 3] = [".git", ".hg", ".svn"];
const DEFAULT_IGNORED_DIRECTORIES: [&str; 8] =
    ["node_modules", "dist", "build", ".next", ".nuxt", ".turbo", ".cache", "coverage"];
const RESPONSE_ENVELOPE_BYTES: usize = 32;

#[derive(Clone, Copy, Debug)]
pub(super) struct Limits {
    pub(super) max_file_bytes: usize,
    pub(super) max_scanned_files: usize,
    pub(super) max_scanned_bytes: usize,
    pub(super) max_visited_dirs: usize,
    pub(super) max_duration: Duration,
    pub(super) max_response_bytes: usize,
}

impl Limits {
    pub(super) const DEFAULT: Self = Self {
        max_file_bytes: MAX_FILE_BYTES,
        max_scanned_files: MAX_SCANNED_FILES,
        max_scanned_bytes: MAX_SCANNED_BYTES,
        max_visited_dirs: MAX_VISITED_DIRS,
        max_duration: MAX_SCAN_DURATION,
        max_response_bytes: MAX_RESPONSE_BYTES,
    };
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(super) struct ContentSearchResponse {
    pub(super) items: Vec<ContentMatch>,
    pub(super) truncated: bool,
}

fn is_vcs_name(name: &str) -> bool {
    VCS_DIRECTORIES.iter().any(|ignored| name.eq_ignore_ascii_case(ignored))
}

fn is_default_ignored_dir(name: &str) -> bool {
    DEFAULT_IGNORED_DIRECTORIES.iter().any(|ignored| name.eq_ignore_ascii_case(ignored))
}

fn dir_key(real: &Path) -> String {
    let text = real.to_string_lossy();
    if cfg!(windows) { text.to_lowercase() } else { text.into_owned() }
}

fn has_reparse_point(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x0400 != 0
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        false
    }
}

/// Ensures a canonicalized filesystem target stays physically inside `root_real`
/// and never enters protected names (`.git`, reserved device names).
fn confined_target(root_real: &Path, target_real: &Path) -> bool {
    target_real.strip_prefix(root_real).is_ok() && links::guard_resolved(root_real, target_real).is_ok()
}

#[cfg(unix)]
fn open_confined_file(path: &Path, _allow_nonlink_reparse: bool) -> Option<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY).open(path).ok()
}

#[cfg(windows)]
fn open_confined_file(path: &Path, allow_nonlink_reparse: bool) -> Option<fs::File> {
    if allow_nonlink_reparse {
        fs::OpenOptions::new().read(true).open(path).ok()
    } else {
        let file = crate::fs_util::nofollow::open_nofollow(path).ok()?;
        let (_, regular) = crate::fs_util::nofollow::handle_identity(&file).ok()?;
        regular.then_some(file)
    }
}

fn read_confined_file(path: &Path, allow_nonlink_reparse: bool, max_bytes: usize) -> Option<Vec<u8>> {
    let file = open_confined_file(path, allow_nonlink_reparse)?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > max_bytes as u64 {
        return None;
    }
    let cap = (meta.len() as usize).min(65_536);
    let mut buf = Vec::with_capacity(cap);
    file.take(max_bytes as u64 + 1).read_to_end(&mut buf).ok()?;
    if buf.is_empty() || buf.len() > max_bytes {
        return None;
    }
    Some(buf)
}

fn read_sorted_names(dir: &Path) -> Option<Vec<std::ffi::OsString>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(dir).ok()? {
        let Ok(entry) = entry else { continue };
        names.push(entry.file_name());
    }
    names.sort_by(|a, b| a.to_string_lossy().cmp(&b.to_string_lossy()).then_with(|| a.cmp(b)));
    Some(names)
}

pub(super) fn search_root(
    root_real: &Path,
    query: &str,
    case_sensitive: bool,
    limit: usize,
    respect_gitignore: bool,
    cancelled: &AtomicBool,
    limits: Limits,
) -> ContentSearchResponse {
    let matcher = Matcher::new(query, case_sensitive);
    let deadline = Instant::now() + limits.max_duration;
    let ancestor_layer = IgnoreLayer::for_ancestors(root_real, respect_gitignore, true);
    let mut stack: Vec<(String, PathBuf, Option<Rc<IgnoreLayer>>)> =
        vec![(String::new(), root_real.to_path_buf(), ancestor_layer)];
    let mut visited_dirs: HashSet<String> = HashSet::new();
    let mut items: Vec<ContentMatch> = Vec::new();
    let mut scratch = ScanScratch::default();
    let mut scanned_files: usize = 0;
    let mut scanned_bytes: usize = 0;
    let mut response_bytes: usize = RESPONSE_ENVELOPE_BYTES;
    let mut truncated = false;

    'walk: while let Some((relative_dir, dir_path, parent_layer)) = stack.pop() {
        if cancelled.load(Ordering::Relaxed) {
            break;
        }
        if Instant::now() >= deadline {
            truncated = true;
            break;
        }
        let Ok(real_dir) = paths::canonicalize(&dir_path) else { continue };
        if !confined_target(root_real, &real_dir) {
            continue;
        }
        if !visited_dirs.insert(dir_key(&real_dir)) {
            continue;
        }
        if visited_dirs.len() > limits.max_visited_dirs {
            truncated = true;
            break;
        }
        let layer = IgnoreLayer::enter_dir(parent_layer, &relative_dir, &real_dir, respect_gitignore, true);
        let Some(names) = read_sorted_names(&real_dir) else { continue };
        let mut child_dirs: Vec<(String, PathBuf, Option<Rc<IgnoreLayer>>)> = Vec::new();

        for os_name in names {
            if cancelled.load(Ordering::Relaxed) {
                break 'walk;
            }
            if Instant::now() >= deadline {
                truncated = true;
                break 'walk;
            }
            let Some(name) = os_name.to_str() else { continue };
            if name.contains(['/', '\\', '\0']) || is_vcs_name(name) || check_component(name).is_err() {
                continue;
            }
            let rel_path = if relative_dir.is_empty() { name.to_owned() } else { format!("{relative_dir}/{name}") };
            if rel_path.len() > 4096 {
                continue;
            }
            let entry_path = real_dir.join(&os_name);
            let Ok(lmeta) = fs::symlink_metadata(&entry_path) else { continue };
            let is_link = lmeta.file_type().is_symlink() || has_reparse_point(&lmeta);

            let (target_path, is_dir, file_len, allow_nonlink_reparse) = if is_link {
                let Ok(target_real) = paths::canonicalize(&entry_path) else { continue };
                if !confined_target(root_real, &target_real) {
                    continue;
                }
                let Ok(tmeta) = fs::metadata(&target_real) else { continue };
                if tmeta.is_dir() {
                    (target_real, true, 0u64, false)
                } else if tmeta.is_file() {
                    let is_real_link = lmeta.file_type().is_symlink() || fs::read_link(&entry_path).is_ok();
                    (target_real, false, tmeta.len(), !is_real_link)
                } else {
                    continue;
                }
            } else if lmeta.is_dir() {
                (entry_path, true, 0u64, false)
            } else if lmeta.is_file() {
                (entry_path, false, lmeta.len(), false)
            } else {
                continue;
            };

            if is_dir {
                let decision = IgnoreLayer::check(layer.as_ref(), &rel_path, true);
                if decision == Decision::Ignored || (decision == Decision::None && is_default_ignored_dir(name)) {
                    continue;
                }
                child_dirs.push((rel_path, target_path, layer.clone()));
                continue;
            }

            if IgnoreLayer::check(layer.as_ref(), &rel_path, false) == Decision::Ignored {
                continue;
            }
            if file_len == 0 || file_len > limits.max_file_bytes as u64 {
                continue;
            }
            if scanned_files >= limits.max_scanned_files
                || scanned_bytes.saturating_add(file_len as usize) > limits.max_scanned_bytes
            {
                truncated = true;
                break 'walk;
            }
            let Some(bytes) = read_confined_file(&target_path, allow_nonlink_reparse, limits.max_file_bytes) else {
                continue;
            };
            scanned_files += 1;
            scanned_bytes = scanned_bytes.saturating_add(bytes.len());

            if memchr::memchr(0, &bytes).is_some() {
                continue;
            }
            let Ok(text) = std::str::from_utf8(&bytes) else { continue };

            for (idx, line) in LineIter::new(text).enumerate() {
                if idx & 0xff == 0 {
                    if cancelled.load(Ordering::Relaxed) {
                        break 'walk;
                    }
                    if Instant::now() >= deadline {
                        truncated = true;
                        break 'walk;
                    }
                }
                let Some((excerpt, submatches)) = matcher.match_line(line, &mut scratch) else {
                    continue;
                };
                if items.len() >= limit {
                    truncated = true;
                    break 'walk;
                }
                let item = ContentMatch { path: rel_path.clone(), line: idx + 1, text: excerpt, submatches };
                let encoded_len = serde_json::to_vec(&item).map(|v| v.len() + 1).unwrap_or(usize::MAX);
                if response_bytes.saturating_add(encoded_len) > limits.max_response_bytes {
                    truncated = true;
                    break 'walk;
                }
                response_bytes += encoded_len;
                items.push(item);
            }
        }

        // Push subdirectories in reverse sorted order so DFS pops them lexicographically.
        for child in child_dirs.into_iter().rev() {
            stack.push(child);
        }
    }

    ContentSearchResponse { items, truncated }
}
