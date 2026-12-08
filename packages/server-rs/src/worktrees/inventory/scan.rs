use super::layout::{
    ConfigStamp, Physical, checkout, config_stamp, git_layout_gone, inventory_read, physical_checkout,
    pre_config_stamps,
};
use super::timing::FallbackTiming;
use crate::{Error, worktrees::linked::native_error};
use futures_util::{StreamExt, stream};
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};

// Leave Git probe slots available for foreground point reads even when
// several catalogue scans need Git to resolve exceptional checkouts.
static ROOT_FALLBACK: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

#[derive(Clone, Copy)]
pub(super) enum RootVerifier {
    Filesystem,
    WorktreeConfig,
    Git,
}

impl RootVerifier {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Filesystem => "filesystem",
            Self::WorktreeConfig => "worktree_config",
            Self::Git => "git",
        }
    }
}

pub(super) struct EffectiveConfig {
    raw: String,
    verifier: RootVerifier,
    stamps: Option<Vec<(PathBuf, Option<ConfigStamp>)>>,
}

impl EffectiveConfig {
    pub(super) async fn read(root: &Path, common: &Path, admin: &Path) -> Result<Self, Error> {
        let candidates = candidate_config_paths(common, admin);
        let pre_stamps = match candidates {
            Some((paths, needs_win_sys)) => inventory_read(move || {
                let mut stamps = Vec::with_capacity(paths.len());
                for path in paths {
                    let stamp = config_stamp(&path)?;
                    stamps.push((path, stamp));
                }
                Some((stamps, needs_win_sys))
            })
            .await
            .ok()
            .flatten(),
            None => None,
        };
        let output =
            crate::git::run_probe(root, &["config", "--show-origin", "--null", "--list", "--includes"], 4 << 20)
                .await
                .map_err(|_| native_error())?
                .ok()
                .map_err(|_| native_error())?
                .text();
        let (raw, extra_paths, saw_win_sys, can_stamp) = parse_origin_config(&output, root);
        let verifier = root_verifier(&raw);
        let stamps = match pre_stamps {
            Some((mut stamps, needs_win_sys)) if can_stamp && (!needs_win_sys || saw_win_sys) => {
                inventory_read(move || {
                    for (path, expected) in &stamps {
                        if config_stamp(path).as_ref() != Some(expected) {
                            return None;
                        }
                    }
                    for path in extra_paths {
                        if stamps.iter().any(|(existing, _)| existing == &path) {
                            continue;
                        }
                        let stamp = config_stamp(&path)?;
                        stamps.push((path, stamp));
                    }
                    Some(stamps)
                })
                .await
                .ok()
                .flatten()
            }
            _ => None,
        };
        Ok(Self { raw, verifier, stamps })
    }

    pub(super) fn verifier(&self) -> RootVerifier {
        self.verifier
    }

    pub(super) async fn unchanged(&self, root: &Path) -> Result<bool, Error> {
        if let Some(stamps) = &self.stamps {
            let stamps = stamps.clone();
            let same = inventory_read(move || {
                stamps.iter().all(|(path, expected)| config_stamp(path).as_ref() == Some(expected))
            })
            .await
            .unwrap_or(false);
            if same {
                return Ok(true);
            }
        }
        Ok(effective_config_raw(root).await? == self.raw)
    }

    #[cfg(test)]
    pub(super) fn uses_stamps(&self) -> bool {
        self.stamps.is_some()
    }
}

async fn effective_config_raw(root: &Path) -> Result<String, Error> {
    let output = crate::git::run_probe(root, &["config", "--null", "--list", "--includes"], 4 << 20)
        .await
        .map_err(|_| native_error())?;
    output.ok().map(|valid| valid.text()).map_err(|_| native_error())
}

fn git_env_bool(name: &str) -> Option<Result<bool, ()>> {
    let raw = std::env::var(name).ok()?;
    let value = match raw.trim().to_ascii_lowercase().as_str() {
        "" | "0" | "false" | "no" | "off" => Ok(false),
        "1" | "true" | "yes" | "on" => Ok(true),
        other => other.parse::<i64>().map(|n| n != 0).map_err(|_| ()),
    };
    Some(value)
}

fn home_dir() -> Option<PathBuf> {
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(home));
    }
    #[cfg(windows)]
    {
        if let (Some(drive), Some(path)) = (std::env::var_os("HOMEDRIVE"), std::env::var_os("HOMEPATH")) {
            let mut full = drive;
            full.push(path);
            if !full.is_empty() {
                return Some(PathBuf::from(full));
            }
        }
        if let Some(profile) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(profile));
        }
    }
    None
}

fn push_unique(paths: &mut Vec<PathBuf>, path: PathBuf) {
    if !paths.contains(&path) {
        paths.push(path);
    }
}

fn candidate_config_paths(common: &Path, admin: &Path) -> Option<(Vec<PathBuf>, bool)> {
    let mut paths = vec![common.join("config"), admin.join("config.worktree")];
    if let Some(global) = std::env::var_os("GIT_CONFIG_GLOBAL") {
        if !global.is_empty() {
            let path = PathBuf::from(global);
            if !path.is_absolute() {
                return None;
            }
            push_unique(&mut paths, path);
        }
    } else {
        let home = home_dir()?;
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
            let path = PathBuf::from(xdg);
            if !path.is_absolute() {
                return None;
            }
            push_unique(&mut paths, path.join("git").join("config"));
        } else {
            push_unique(&mut paths, home.join(".config").join("git").join("config"));
        }
        push_unique(&mut paths, home.join(".gitconfig"));
    }
    let no_system = match git_env_bool("GIT_CONFIG_NOSYSTEM") {
        None => false,
        Some(Ok(flag)) => flag,
        Some(Err(())) => return None,
    };
    let needs_windows_system_origin = if !no_system {
        if let Some(system) = std::env::var_os("GIT_CONFIG_SYSTEM") {
            if !system.is_empty() {
                let path = PathBuf::from(system);
                if !path.is_absolute() {
                    return None;
                }
                push_unique(&mut paths, path);
            }
            false
        } else {
            #[cfg(unix)]
            {
                push_unique(&mut paths, PathBuf::from("/etc/gitconfig"));
                false
            }
            #[cfg(windows)]
            {
                if let Some(pd) = std::env::var_os("PROGRAMDATA").filter(|v| !v.is_empty()) {
                    push_unique(&mut paths, PathBuf::from(pd).join("Git").join("config"));
                }
                true
            }
        }
    } else {
        false
    };
    Some((paths, needs_windows_system_origin))
}

fn parse_origin_config(output: &str, root: &Path) -> (String, Vec<PathBuf>, bool, bool) {
    let mut parts: Vec<&str> = output.split('\0').collect();
    if parts.last() == Some(&"") {
        parts.pop();
    }
    let mut raw = String::with_capacity(output.len());
    let mut extra_paths = Vec::new();
    let mut saw_windows_system_origin = false;
    let mut can_stamp = parts.len().is_multiple_of(2);
    for pair in parts.chunks_exact(2) {
        let (origin, entry) = (pair[0], pair[1]);
        raw.push_str(entry);
        raw.push('\0');
        let origin_path = if origin == "command line:" {
            None
        } else if let Some(raw_path) = origin.strip_prefix("file:") {
            if cfg!(windows) {
                let lower = raw_path.to_ascii_lowercase();
                if lower.ends_with("/etc/gitconfig") || lower.ends_with("\\etc\\gitconfig") {
                    saw_windows_system_origin = true;
                }
            }
            let path = Path::new(raw_path);
            let resolved = if path.is_absolute() { path.to_path_buf() } else { root.join(path) };
            push_unique(&mut extra_paths, resolved.clone());
            Some(resolved)
        } else {
            can_stamp = false;
            None
        };
        let (key, value) = entry.split_once('\n').unwrap_or((entry, ""));
        if key == "include.path" {
            if let Some(rest) = value.strip_prefix("~/").or_else(|| value.strip_prefix("~\\")) {
                if let Some(home) = home_dir() {
                    push_unique(&mut extra_paths, home.join(rest));
                } else {
                    can_stamp = false;
                }
            } else if value.starts_with('~') {
                can_stamp = false;
            } else if Path::new(value).is_absolute() {
                push_unique(&mut extra_paths, PathBuf::from(value));
            } else if let Some(parent) = origin_path.as_deref().and_then(Path::parent) {
                push_unique(&mut extra_paths, parent.join(value));
            } else {
                can_stamp = false;
            }
        }
    }
    (raw, extra_paths, saw_windows_system_origin, can_stamp)
}

pub(super) fn root_verifier(config: &str) -> RootVerifier {
    // GIT_CEILING_DIRECTORIES only stops upward traversal; sibling_checkout inspects
    // exact worktree roots that directly contain their own `.git` entry.
    const OVERRIDES: &[&str] = &[
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    ];
    let mut verifier = RootVerifier::Filesystem;
    for entry in config.split('\0') {
        let (key, value) = entry.split_once('\n').unwrap_or((entry, ""));
        if key == "core.worktree" || key.starts_with("includeif.") || (key == "core.bare" && value != "false") {
            return RootVerifier::Git;
        }
        if key == "extensions.worktreeconfig" {
            verifier = RootVerifier::WorktreeConfig;
        }
    }
    if OVERRIDES.iter().any(|key| std::env::var_os(key).is_some()) { RootVerifier::Git } else { verifier }
}

pub(super) async fn sibling_checkout(
    root: &Path,
    scope: &Path,
    verifier: RootVerifier,
    fallback: Option<&FallbackTiming>,
) -> Result<Option<Physical>, Error> {
    let local = root.to_path_buf();
    let gone = || {
        let root = root.to_path_buf();
        inventory_read(move || git_layout_gone(&root))
    };
    let fast = if matches!(verifier, RootVerifier::Git) {
        None
    } else {
        inventory_read(move || {
            let result = crate::automation::diagnostics::suppress_sync(|| filesystem_checkout(&local));
            let layout_gone = result.is_err() && git_layout_gone(&local);
            match result {
                // An absent config.worktree cannot override Git discovery. Its
                // absence is fenced by Physical's config stamp until publication.
                Ok(check) if matches!(verifier, RootVerifier::WorktreeConfig) && check.stamp[1].is_some() => None,
                // Let Git apply its protected safe.directory policy for owners
                // other than the account running the server.
                Ok(check) if !default_owner(&check) => None,
                result => Some((result, layout_gone)),
            }
        })
        .await
        .map_err(|_| native_error())?
    };
    let (result, layout_gone) = match fast {
        Some(checked) => checked,
        None => {
            let wait_started = Instant::now();
            let _slot = ROOT_FALLBACK.acquire().await.map_err(|_| native_error())?;
            if let Some(timing) = fallback {
                timing.record(wait_started.elapsed());
            }
            let result = crate::automation::diagnostics::suppress(checkout(root)).await;
            let layout_gone = result.is_err() && gone().await.unwrap_or(false);
            (result, layout_gone)
        }
    };
    match result {
        Ok(check) => Ok(Some(check)),
        Err(_) if layout_gone => {
            crate::bench::route_trace(format_args!("worktree-omitted layout-gone"));
            Ok(None)
        }
        Err(error) if root.starts_with(scope) => {
            crate::automation::diagnostics::record_response_error(&error, std::panic::Location::caller());
            Err(error)
        }
        Err(_) => Ok(None),
    }
}

fn filesystem_checkout(root: &Path) -> Result<Physical, Error> {
    // The porcelain and native inventories already agree on this exact root. A
    // missing marker must never fall back to discovering an enclosing checkout.
    let pre = pre_config_stamps(root, true).ok_or_else(|| native_error())?;
    let (common, admin, _) = &pre;
    physical_checkout(root, root.to_owned(), admin.clone(), common.clone(), Some(pre))
}

fn default_owner(check: &Physical) -> bool {
    let owned = |path: &Path| crate::shared::data_owner::owned_by_current_user(path).unwrap_or(false);
    owned(&check.root) && owned(&check.admin) && (check.marker.is_none() || owned(&check.root.join(".git")))
}

/// Keep native order (including the first error), stop admitting work after a
/// failure, and settle the bounded work already admitted before returning.
pub(super) async fn bounded<T, U, F: Future<Output = Result<U, Error>>>(
    entries: Vec<T>,
    read: impl Fn(T) -> F,
) -> Result<Vec<U>, Error> {
    let failed = AtomicBool::new(false);
    let mut results: Vec<_> =
        stream::iter(entries.into_iter().enumerate().take_while(|_| !failed.load(Ordering::Relaxed)))
            .map(|(index, entry)| {
                let read = read(entry);
                let failed = &failed;
                async move {
                    let result = read.await;
                    if result.is_err() {
                        failed.store(true, Ordering::Relaxed);
                    }
                    (index, result)
                }
            })
            .buffer_unordered(32)
            .collect()
            .await;
    results.sort_unstable_by_key(|(index, _)| *index);
    results.into_iter().map(|(_, result)| result).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[tokio::test]
    async fn effective_config_stamps_skip_second_git_call_and_catch_edits_and_includes() {
        let _serial = crate::git::test_git_serial().await;
        let base = crate::shared::test_dir("effective-config-stamps");
        let root = base.join("repo");
        std::fs::create_dir_all(&root).unwrap();
        let ok = crate::git::run(&root, &["init", "-q"], 4096).await.unwrap();
        assert_eq!(ok.code, 0);
        let common = dunce::canonicalize(root.join(".git")).unwrap();

        // Reference raw output matches `--show-origin` reconstruction byte-for-byte.
        let timing = Arc::new(crate::git::GitTiming::default());
        let cfg =
            crate::git::with_timing(timing.clone(), EffectiveConfig::read(&root, &common, &common)).await.unwrap();
        assert_eq!(timing.calls(), 1);
        assert!(cfg.uses_stamps(), "effective config should use file stamps on a standard checkout");
        let direct = effective_config_raw(&root).await.unwrap();
        assert_eq!(cfg.raw, direct);

        // Unchanged recheck uses filesystem stamps without spawning Git again.
        assert!(crate::git::with_timing(timing.clone(), cfg.unchanged(&root)).await.unwrap());
        assert_eq!(timing.calls(), 1, "unchanged recheck must not spawn a second git config");

        // Local `.git/config` mutation is caught.
        let included = base.join("extra.gitconfig");
        let set = crate::git::run(&root, &["config", "--local", "include.path", included.to_str().unwrap()], 4096)
            .await
            .unwrap();
        assert_eq!(set.code, 0);
        assert!(!cfg.unchanged(&root).await.unwrap(), "local config edit must invalidate effective config");

        // Re-read with a missing `include.path` target: creating that file later must be detected.
        let cfg_with_missing_include = EffectiveConfig::read(&root, &common, &common).await.unwrap();
        assert!(cfg_with_missing_include.uses_stamps());
        assert!(cfg_with_missing_include.unchanged(&root).await.unwrap());
        std::fs::write(&included, "[fixture]\n\tcreated = yes\n").unwrap();
        assert!(
            !cfg_with_missing_include.unchanged(&root).await.unwrap(),
            "creating a previously missing include.path file must invalidate effective config"
        );

        // Re-read with the existing `include.path` target: editing it later must be detected.
        let cfg_with_include = EffectiveConfig::read(&root, &common, &common).await.unwrap();
        assert!(cfg_with_include.uses_stamps());
        assert!(cfg_with_include.unchanged(&root).await.unwrap());
        std::fs::write(&included, "[fixture]\n\tcreated = modified\n").unwrap();
        assert!(
            !cfg_with_include.unchanged(&root).await.unwrap(),
            "editing an included config file must invalidate effective config"
        );

        let _ = std::fs::remove_dir_all(&base);
    }
}
