use super::layout::{Physical, checkout, git_layout_gone, inventory_read, physical_checkout, pre_config_stamps};
use super::timing::FallbackTiming;
use crate::{Error, worktrees::linked::native_error};
use futures_util::{StreamExt, stream};
use std::{
    path::Path,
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

pub(super) async fn effective_config(root: &Path) -> Result<String, Error> {
    let output = crate::git::run_probe(root, &["config", "--null", "--list", "--includes"], 4 << 20)
        .await
        .map_err(|_| native_error())?;
    output.ok().map(|valid| valid.text()).map_err(|_| native_error())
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
