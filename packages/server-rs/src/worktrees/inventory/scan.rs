use super::layout::{
    ConfigStamp, Physical, checkout, config_stamp, git_layout_gone, inventory_read, physical_checkout,
    pre_config_stamps,
};
use super::timing::FallbackTiming;
use crate::{Error, worktrees::linked::native_error};
use futures_util::{StreamExt, stream};
use std::{
    collections::HashSet,
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};

// Leave Git probe slots available for foreground point reads even when
// several catalogue scans need Git to resolve exceptional checkouts.
static ROOT_FALLBACK: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
const MAX_INCLUDE_IF_BYTES: u64 = 256 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

#[derive(Clone, Debug, PartialEq)]
pub(super) struct EffectiveConfig {
    raw: String,
    verifier: RootVerifier,
    include_if_stamps: Vec<(PathBuf, Option<ConfigStamp>)>,
}

impl EffectiveConfig {
    pub(super) fn verifier(&self) -> RootVerifier {
        self.verifier
    }
}

pub(super) async fn effective_config(root: &Path) -> Result<EffectiveConfig, Error> {
    let output = crate::git::run_probe(root, &["config", "--null", "--list", "--includes", "--show-origin"], 4 << 20)
        .await
        .map_err(|_| native_error())?;
    let raw = output.ok().map(|valid| valid.text()).map_err(|_| native_error())?;
    let root = root.to_path_buf();
    inventory_read(move || analyze_effective_config(&root, raw)).await.map_err(|_| native_error())
}

const DISCOVERY_OVERRIDES: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
];

fn resolve_include_path(root: &Path, origin: &str, target: &str) -> Option<PathBuf> {
    let origin_file = origin.strip_prefix("file:")?;
    let target = target.trim();
    if target.is_empty() || target.starts_with("\\\\") || target.starts_with("//") {
        return None;
    }
    if let Some(rest) = target.strip_prefix("~/").or_else(|| target.strip_prefix("~\\")) {
        let home = std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .or_else(|| cfg!(windows).then(|| std::env::var_os("USERPROFILE")).flatten().filter(|v| !v.is_empty()))?;
        return Some(PathBuf::from(home).join(rest));
    }
    if target.starts_with('~') {
        return None;
    }
    let path = Path::new(target);
    if path.is_absolute() {
        return Some(path.to_path_buf());
    }
    // Conservatively reject Windows drive-relative paths (`\foo`, `/foo`, `C:foo`).
    #[cfg(windows)]
    {
        let bytes = target.as_bytes();
        if target.starts_with('\\')
            || target.starts_with('/')
            || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
        {
            return None;
        }
    }
    let origin_path = Path::new(origin_file);
    let origin_abs = if origin_path.is_absolute() { origin_path.to_path_buf() } else { root.join(origin_path) };
    Some(origin_abs.parent()?.join(path))
}

fn config_bytes_are_discovery_safe(bytes: &[u8]) -> bool {
    // Reject backslash line continuations so split directives always fall back to Git.
    if bytes.windows(2).any(|w| w == b"\\\n") || bytes.windows(3).any(|w| w == b"\\\r\n") {
        return false;
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut section = String::new();
    for raw_line in text.lines() {
        let mut rest = raw_line.trim_start();
        while !rest.is_empty() {
            if rest.starts_with('#') || rest.starts_with(';') {
                break;
            }
            if let Some(after_open) = rest.strip_prefix('[') {
                // Find the unquoted closing `]` for the section header.
                let mut in_quotes = false;
                let mut escaped = false;
                let mut close_idx = None;
                for (i, ch) in after_open.char_indices() {
                    if escaped {
                        escaped = false;
                    } else if in_quotes {
                        if ch == '\\' {
                            escaped = true;
                        } else if ch == '"' {
                            in_quotes = false;
                        }
                    } else if ch == '"' {
                        in_quotes = true;
                    } else if ch == ']' {
                        close_idx = Some(i);
                        break;
                    }
                }
                let Some(end) = close_idx else {
                    return false;
                };
                let header = after_open[..end].trim();
                let name = header
                    .split(|c: char| c.is_ascii_whitespace() || c == '"' || c == '.')
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if name.is_empty() || matches!(name.as_str(), "include" | "includeif") {
                    return false;
                }
                section = name;
                rest = after_open[end + 1..].trim_start();
                continue;
            }
            let key_part = rest.split(['=', '#', ';']).next().unwrap_or("").trim();
            if key_part.is_empty()
                || key_part.contains('"')
                || key_part.contains('\\')
                || key_part.chars().any(char::is_whitespace)
            {
                return false;
            }
            let key = key_part.to_ascii_lowercase();
            if (section == "core" && matches!(key.as_str(), "worktree" | "bare"))
                || (section == "extensions" && key == "worktreeconfig")
            {
                return false;
            }
            break;
        }
    }
    true
}

fn include_file_is_discovery_safe(path: &Path) -> Option<Option<ConfigStamp>> {
    let before = config_stamp(path)?;
    let Some(ref stamp) = before else {
        return Some(None);
    };
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NONBLOCK);
    }
    let file = opts.open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_INCLUDE_IF_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_INCLUDE_IF_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_INCLUDE_IF_BYTES {
        return None;
    }
    if config_stamp(path)?.as_ref() != Some(stamp) {
        return None;
    }
    if !config_bytes_are_discovery_safe(&bytes) {
        return None;
    }
    Some(before)
}

fn analyze_effective_config(root: &Path, raw: String) -> EffectiveConfig {
    let mut verifier = RootVerifier::Filesystem;
    let mut include_if_stamps = Vec::new();
    let mut seen_includes = HashSet::new();
    let mut fields = raw.split('\0');
    while let Some(origin) = fields.next() {
        if origin.is_empty() {
            break;
        }
        let Some(entry) = fields.next() else {
            verifier = RootVerifier::Git;
            break;
        };
        let (key, value) = entry.split_once('\n').unwrap_or((entry, ""));
        if key == "core.worktree" || (key == "core.bare" && value != "false") {
            verifier = RootVerifier::Git;
            break;
        }
        if key == "extensions.worktreeconfig" {
            verifier = RootVerifier::WorktreeConfig;
        } else if key.starts_with("includeif.") {
            if !key.ends_with(".path") {
                continue;
            }
            let Some(path) = resolve_include_path(root, origin, value) else {
                verifier = RootVerifier::Git;
                break;
            };
            if seen_includes.insert(path.clone()) {
                match include_file_is_discovery_safe(&path) {
                    Some(stamp) => include_if_stamps.push((path, stamp)),
                    None => {
                        verifier = RootVerifier::Git;
                        break;
                    }
                }
            }
        }
    }
    if DISCOVERY_OVERRIDES.iter().any(|key| std::env::var_os(key).is_some()) {
        verifier = RootVerifier::Git;
    }
    if matches!(verifier, RootVerifier::Git) {
        include_if_stamps.clear();
    }
    EffectiveConfig { raw, verifier, include_if_stamps }
}

#[cfg(test)]
pub(super) fn root_verifier(config: &str) -> RootVerifier {
    // GIT_CEILING_DIRECTORIES only stops upward traversal; sibling_checkout inspects
    // exact worktree roots that directly contain their own `.git` entry.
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
    if DISCOVERY_OVERRIDES.iter().any(|key| std::env::var_os(key).is_some()) { RootVerifier::Git } else { verifier }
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

    fn show_origin(origin: &Path, key: &str, value: &str) -> String {
        format!("file:{}\0{key}\n{value}\0", origin.to_string_lossy())
    }

    #[test]
    fn benign_include_if_keeps_filesystem_verifier_and_stamps_target() {
        let dir = crate::shared::test_dir("scan-include-if-benign");
        let base_cfg = dir.join("gitconfig");
        let extra = dir.join("work.gitconfig");
        std::fs::write(
            &extra,
            "# included worktree config comment\n[user]\n\tname = Included User\n\temail = bare@worktree.example\n",
        )
        .unwrap();
        let raw = show_origin(&base_cfg, "includeif.gitdir:~/work/.path", "work.gitconfig");
        let before = analyze_effective_config(&dir, raw.clone());
        assert_eq!(before.verifier(), RootVerifier::Filesystem);
        assert_eq!(before.include_if_stamps.len(), 1);
        assert!(before.include_if_stamps[0].1.is_some());

        // Modifying the included file changes the recorded stamp so ConfigAfter catches it.
        std::fs::write(&extra, "[user]\n\tname = Changed User\n\temail = work2@example.com\n").unwrap();
        let after = analyze_effective_config(&dir, raw);
        assert_ne!(before, after);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn discovery_affecting_or_nested_include_if_falls_back_to_git() {
        let dir = crate::shared::test_dir("scan-include-if-git");
        let base_cfg = dir.join("gitconfig");
        for (name, body) in [
            ("wt.gitconfig", "[core]\n\tworktree = /elsewhere\n"),
            ("bare.gitconfig", "[core]\n\tbare = true\n"),
            ("inline_bare.gitconfig", "[core] bare\n"),
            ("wtcfg.gitconfig", "[extensions]\n\tworktreeConfig = true\n"),
            ("nested.gitconfig", "[include]\n\tpath = other.gitconfig\n"),
            ("nested_if.gitconfig", "[includeIf \"gitdir:~/x/\"]\n\tpath = other.gitconfig\n"),
            ("cont.gitconfig", "[core]\n\twork\\\ntree = /elsewhere\n"),
            ("malformed.gitconfig", "[core\n\tbare = false\n"),
        ] {
            let target = dir.join(name);
            std::fs::write(&target, body).unwrap();
            let raw = show_origin(&base_cfg, "includeif.gitdir:~/work/.path", name);
            let analyzed = analyze_effective_config(&dir, raw);
            assert_eq!(analyzed.verifier(), RootVerifier::Git, "{name} must fall back to Git");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_include_if_target_is_stamped_as_absent_until_created() {
        let dir = crate::shared::test_dir("scan-include-if-missing");
        let base_cfg = dir.join("gitconfig");
        let raw = show_origin(&base_cfg, "includeif.gitdir:~/work/.path", "absent.gitconfig");
        let before = analyze_effective_config(&dir, raw.clone());
        assert_eq!(before.verifier(), RootVerifier::Filesystem);
        assert_eq!(before.include_if_stamps.len(), 1);
        assert!(before.include_if_stamps[0].1.is_none());

        std::fs::write(dir.join("absent.gitconfig"), "[user]\n\tname = Appeared\n").unwrap();
        let after = analyze_effective_config(&dir, raw);
        assert_ne!(before, after);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn relative_origin_resolves_against_repo_root() {
        let dir = crate::shared::test_dir("scan-include-if-rel-origin");
        let git_dir = dir.join(".git");
        std::fs::create_dir_all(&git_dir).unwrap();
        let extra = git_dir.join("extra.gitconfig");
        std::fs::write(&extra, "[core]\n\tworktree = /elsewhere\n").unwrap();
        let raw = format!("file:.git/config\0includeif.gitdir:~/work/.path\nextra.gitconfig\0");
        let analyzed = analyze_effective_config(&dir, raw);
        assert_eq!(analyzed.verifier(), RootVerifier::Git);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
