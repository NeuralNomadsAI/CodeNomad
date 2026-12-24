//! Effective Git configuration snapshot, file-stamp verification, and narrow `includeIf` inspection.
mod parse;
#[cfg(test)]
mod tests;

use super::layout::{Physical, inventory_read};
use super::scan::RootVerifier;
#[cfg(all(test, windows))]
use crate::git_exec::config_watch::push_system_prefixes;
use crate::git_exec::config_watch::{
    ConfigEnvSnapshot, ConfigStamp, admit_local_path, candidate_config_paths, config_stamp_unchecked,
    include_if_condition_is_watch_safe, is_null_device, resolve_include_target, resolve_origin_path, stamp_all,
    stamps_match,
};
use crate::{Error, worktrees::linked::native_error};
use parse::{include_if_file_is_topology_safe, repository_file_is_topology_safe};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::{Path, PathBuf},
};

const MAX_INCLUDE_IF_BYTES: usize = 256 * 1024;
const MAX_CONFIG_OUTPUT_BYTES: usize = 4 << 20;

const OVERRIDE_ENV_KEYS: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
];

#[derive(Clone)]
struct ConfigWatch {
    env: ConfigEnvSnapshot,
    files: Vec<(PathBuf, Option<ConfigStamp>)>,
}

/// Filesystem-only check for the read fast path: neither the repository `config` nor the
/// checkout's `config.worktree` may move a worktree. Anything else is left to Git.
pub(in crate::worktrees) fn config_keeps_worktree(common: &Path, admin: &Path) -> bool {
    std::fs::read(common.join("config")).is_ok_and(|bytes| repository_file_is_topology_safe(&bytes))
        && match std::fs::read(admin.join("config.worktree")) {
            Ok(bytes) => include_if_file_is_topology_safe(&bytes),
            Err(err) => err.kind() == std::io::ErrorKind::NotFound,
        }
}

#[derive(Clone)]
pub(super) struct EffectiveConfig {
    raw: String,
    verifier: RootVerifier,
    watch: Option<ConfigWatch>,
    /// `includeIf.*.path` files whose contents were inspected to keep a non-Git verifier.
    /// Verified even when `watch` falls back to re-running `git config`, because a sibling-only
    /// conditional include can change without altering `git config` output at the opened root.
    include_if_files: Vec<(PathBuf, Option<ConfigStamp>)>,
}

impl EffectiveConfig {
    pub(super) fn verifier(&self) -> RootVerifier {
        self.verifier
    }

    pub(super) fn root_proof_reusable(&self, local: &Physical, main: &Physical) -> bool {
        self.watch.is_some()
            && match self.verifier {
                RootVerifier::Filesystem => true,
                RootVerifier::WorktreeConfig => local.stamp[1].is_none() && main.stamp[1].is_none(),
                RootVerifier::Git => false,
            }
    }

    pub(super) fn is_unchanged_sync(&self) -> bool {
        self.watch.as_ref().is_some_and(|w| ConfigEnvSnapshot::current() == w.env && stamps_match(&w.files))
            && stamps_match(&self.include_if_files)
    }

    pub(super) async fn load(root: &Path, common: &Path, admin: &Path) -> Result<Self, Error> {
        let guard_env = crate::git_exec::capture_guard_env();
        let env = guard_env.config().clone();
        let base_paths = candidate_config_paths(common, admin, &env);
        let pre_stamps = match base_paths.clone() {
            Some(paths) => inventory_read(move || stamp_all(&paths)).await.map_err(|_| native_error())?,
            None => None,
        };
        let raw = raw_effective_config(root).await?;
        let root_owned = root.to_path_buf();
        let common_owned = common.to_path_buf();
        let admin_owned = admin.to_path_buf();
        let analyzed = inventory_read(move || {
            let analyzed = analyze_config(&root_owned, raw, env, base_paths, pre_stamps);
            if analyzed.include_if_files.is_empty()
                && let Some(watch) = &analyzed.watch
            {
                crate::git_exec::seed_filter_cache_from_listing(
                    &root_owned,
                    &common_owned,
                    &admin_owned,
                    guard_env,
                    &watch.files,
                    &analyzed.raw,
                );
            }
            analyzed
        })
        .await
        .map_err(|_| native_error())?;
        Ok(analyzed)
    }

    pub(super) async fn verify_unchanged(&self, root: &Path) -> Result<bool, Error> {
        let env_matches = self.watch.as_ref().is_some_and(|w| ConfigEnvSnapshot::current() == w.env);
        let watch_files = if env_matches { self.watch.as_ref().map(|w| w.files.clone()) } else { None };
        let inc_files = self.include_if_files.clone();
        if watch_files.is_some() || !inc_files.is_empty() {
            let outcome = inventory_read(move || {
                if !stamps_match(&inc_files) {
                    return Some(false);
                }
                watch_files.as_deref().is_some_and(stamps_match).then_some(true)
            })
            .await
            .map_err(|_| native_error())?;
            if let Some(unchanged) = outcome {
                return Ok(unchanged);
            }
        }
        Ok(raw_effective_config(root).await? == self.raw)
    }
}

async fn raw_effective_config(root: &Path) -> Result<String, Error> {
    let output = crate::git_exec::run_probe(
        root,
        &["config", "--show-origin", "--show-scope", "--null", "--list", "--includes"],
        MAX_CONFIG_OUTPUT_BYTES,
    )
    .await
    .map_err(|err| if crate::git_exec::is_missing_git(&err) { err } else { native_error() })?;
    output.ok().map(|valid| valid.text()).map_err(|_| native_error())
}

fn read_bounded_config_file(path: &Path) -> Option<Vec<u8>> {
    if !admit_local_path(path) {
        return None;
    }
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_INCLUDE_IF_BYTES as u64 {
        return None;
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NONBLOCK);
    }
    let file = opts.open(path).ok()?;
    let opened_meta = file.metadata().ok()?;
    if !opened_meta.is_file() || opened_meta.len() > MAX_INCLUDE_IF_BYTES as u64 {
        return None;
    }
    let mut bytes = Vec::new();
    file.take((MAX_INCLUDE_IF_BYTES + 1) as u64).read_to_end(&mut bytes).ok()?;
    (bytes.len() <= MAX_INCLUDE_IF_BYTES).then_some(bytes)
}

fn analyze_config(
    root: &Path,
    raw: String,
    env: ConfigEnvSnapshot,
    base_paths: Option<Vec<PathBuf>>,
    pre_stamps: Option<BTreeMap<PathBuf, Option<ConfigStamp>>>,
) -> EffectiveConfig {
    let mut verifier = RootVerifier::Filesystem;
    let mut watch_ok = pre_stamps.is_some();
    let mut watched_paths: BTreeSet<PathBuf> = base_paths.unwrap_or_default().into_iter().collect();
    let mut include_if_targets = BTreeSet::new();

    let mut parts = raw.split_terminator('\0');
    while let Some(_scope) = parts.next() {
        let Some(origin) = parts.next() else {
            return EffectiveConfig { raw, verifier: RootVerifier::Git, watch: None, include_if_files: Vec::new() };
        };
        let Some(entry) = parts.next() else {
            return EffectiveConfig { raw, verifier: RootVerifier::Git, watch: None, include_if_files: Vec::new() };
        };
        let origin_path = if origin == "command line:" {
            None
        } else if let Some(file_path) = origin.strip_prefix("file:") {
            if is_null_device(Path::new(file_path)) {
                None
            } else if let Some(resolved) = resolve_origin_path(root, file_path) {
                watched_paths.insert(resolved.clone());
                Some(resolved)
            } else {
                watch_ok = false;
                None
            }
        } else {
            watch_ok = false;
            None
        };

        let (key, value) = entry.split_once('\n').unwrap_or((entry, ""));
        if key == "core.worktree" || (key == "core.bare" && value != "false") {
            verifier = RootVerifier::Git;
        } else if key == "extensions.worktreeconfig" && matches!(verifier, RootVerifier::Filesystem) {
            verifier = RootVerifier::WorktreeConfig;
        } else if key == "include.path" {
            if is_null_device(Path::new(value)) {
                // Including the null device cannot load any configuration.
            } else if let Some(target) = resolve_include_target(origin_path.as_deref(), value, &env) {
                watched_paths.insert(target);
            } else {
                watch_ok = false;
            }
        } else if key.starts_with("includeif.") {
            if !include_if_condition_is_watch_safe(key) {
                watch_ok = false;
            }
            if key.ends_with(".path") && is_null_device(Path::new(value)) {
                // Including the null device is empty and cannot set topology keys.
            } else if key.ends_with(".path")
                && let Some(target) = resolve_include_target(origin_path.as_deref(), value, &env)
            {
                // Unmatched `includeIf` targets are verified via `include_if_files` (stamped
                // before and after reading their contents). Matched `includeIf` targets already
                // appear above as `file:` origins in `watched_paths` and fail closed on `watch`.
                include_if_targets.insert(target);
            } else {
                verifier = RootVerifier::Git;
                watch_ok = false;
            }
        }
    }

    if OVERRIDE_ENV_KEYS.iter().any(|key| std::env::var_os(key).is_some()) {
        verifier = RootVerifier::Git;
    }

    let mut include_if_files = Vec::new();
    if !matches!(verifier, RootVerifier::Git) {
        for target in &include_if_targets {
            let Some(Some(before)) = config_stamp_unchecked(target) else {
                verifier = RootVerifier::Git;
                watch_ok = false;
                break;
            };
            let Some(bytes) = read_bounded_config_file(target) else {
                verifier = RootVerifier::Git;
                watch_ok = false;
                break;
            };
            let Some(Some(after)) = config_stamp_unchecked(target) else {
                verifier = RootVerifier::Git;
                watch_ok = false;
                break;
            };
            if before != after || !include_if_file_is_topology_safe(&bytes) {
                verifier = RootVerifier::Git;
                watch_ok = false;
                break;
            }
            include_if_files.push((target.clone(), Some(before)));
        }
    }
    if matches!(verifier, RootVerifier::Git) {
        if !include_if_targets.is_empty() {
            watch_ok = false;
        }
        include_if_files.clear();
    }

    let watch = if watch_ok {
        let all_paths: Vec<PathBuf> = watched_paths.into_iter().collect();
        stamp_all(&all_paths).and_then(|post| {
            // Every path in `post` must have been stamped before `git config` ran so no file
            // discovered only via `--show-origin` or `include.path` can slip through a TOCTOU gap.
            let pre_clean = pre_stamps.as_ref().is_some_and(|pre| {
                post.keys().all(|path| pre.contains_key(path))
                    && pre.iter().all(|(path, stamp)| post.get(path) == Some(stamp))
            });
            let inc_clean = include_if_files
                .iter()
                .all(|(path, stamp)| post.get(path).map_or(true, |post_stamp| post_stamp == stamp));
            if !inc_clean {
                verifier = RootVerifier::Git;
                include_if_files.clear();
            }
            (pre_clean && inc_clean).then(|| ConfigWatch { env, files: post.into_iter().collect() })
        })
    } else {
        None
    };

    EffectiveConfig { raw, verifier, watch, include_if_files }
}

#[cfg(test)]
pub(super) fn root_verifier_from_entries(entries: &str) -> RootVerifier {
    let mut raw = String::new();
    for entry in entries.split('\0').filter(|e| !e.is_empty()) {
        raw.push_str("local\0command line:\0");
        raw.push_str(entry);
        raw.push('\0');
    }
    analyze_config(Path::new("."), raw, ConfigEnvSnapshot::current(), None, None).verifier()
}
