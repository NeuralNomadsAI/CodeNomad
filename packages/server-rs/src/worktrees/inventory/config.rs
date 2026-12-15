//! Effective Git configuration snapshot, file-stamp verification, and narrow `includeIf` inspection.
mod parse;
#[cfg(test)]
mod tests;

pub(crate) use super::layout::{ConfigStamp, locate_git_layout};
use super::layout::{Physical, config_stamp_unchecked, inventory_read};
use super::scan::RootVerifier;
use crate::{Error, worktrees::linked::native_error};
use parse::include_if_file_is_topology_safe;
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    io::Read,
    path::{Path, PathBuf},
    sync::OnceLock,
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

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ConfigEnvSnapshot {
    global: Option<OsString>,
    system: Option<OsString>,
    no_system: Option<OsString>,
    home: Option<OsString>,
    user_profile: Option<OsString>,
    home_drive: Option<OsString>,
    home_path: Option<OsString>,
    xdg_config_home: Option<OsString>,
    program_data: Option<OsString>,
    hooks: &'static str,
}

impl ConfigEnvSnapshot {
    pub(crate) fn current() -> Self {
        Self {
            global: std::env::var_os("GIT_CONFIG_GLOBAL"),
            system: std::env::var_os("GIT_CONFIG_SYSTEM"),
            no_system: std::env::var_os("GIT_CONFIG_NOSYSTEM"),
            home: std::env::var_os("HOME"),
            user_profile: std::env::var_os("USERPROFILE"),
            home_drive: std::env::var_os("HOMEDRIVE"),
            home_path: std::env::var_os("HOMEPATH"),
            xdg_config_home: std::env::var_os("XDG_CONFIG_HOME"),
            program_data: std::env::var_os("PROGRAMDATA"),
            hooks: crate::git::hooks(),
        }
    }

    fn no_system(&self) -> bool {
        self.no_system.as_deref().and_then(|v| v.to_str()).is_some_and(|s| {
            let trimmed = s.trim();
            trimmed.eq_ignore_ascii_case("1")
                || trimmed.eq_ignore_ascii_case("true")
                || trimmed.eq_ignore_ascii_case("yes")
                || trimmed.eq_ignore_ascii_case("on")
        })
    }

    fn home_dirs(&self) -> Vec<PathBuf> {
        let mut homes = Vec::new();
        let mut push = |path: PathBuf| {
            if !path.as_os_str().is_empty() && !homes.contains(&path) {
                homes.push(path);
            }
        };
        if let Some(home) = self.home.as_deref().filter(|v| !v.is_empty()) {
            push(PathBuf::from(home));
        }
        #[cfg(windows)]
        {
            if let (Some(drive), Some(path)) = (
                self.home_drive.as_deref().filter(|v| !v.is_empty()),
                self.home_path.as_deref().filter(|v| !v.is_empty()),
            ) {
                let mut combined = drive.to_os_string();
                combined.push(path);
                push(PathBuf::from(combined));
            }
            if let Some(profile) = self.user_profile.as_deref().filter(|v| !v.is_empty()) {
                push(PathBuf::from(profile));
            }
        }
        homes
    }

    /// Unique home directory for expanding `~/` in `include.path` / `includeIf.*.path`.
    fn tilde_home(&self) -> Option<PathBuf> {
        if let Some(home) = self.home.as_deref().filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(home));
        }
        #[cfg(windows)]
        {
            let homes = self.home_dirs();
            if homes.len() == 1 {
                return homes.into_iter().next();
            }
            None
        }
        #[cfg(not(windows))]
        {
            None
        }
    }
}

#[derive(Clone)]
struct ConfigWatch {
    env: ConfigEnvSnapshot,
    files: Vec<(PathBuf, Option<ConfigStamp>)>,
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
        let guard_env = crate::git::capture_guard_env();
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
                crate::git::seed_filter_cache_from_listing(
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
    let output = crate::git::run_probe(
        root,
        &["config", "--show-origin", "--show-scope", "--null", "--list", "--includes"],
        MAX_CONFIG_OUTPUT_BYTES,
    )
    .await
    .map_err(|err| if crate::git::is_missing_git(&err) { err } else { native_error() })?;
    output.ok().map(|valid| valid.text()).map_err(|_| native_error())
}

pub(crate) fn is_null_device(path: &Path) -> bool {
    let text = path.to_string_lossy();
    #[cfg(windows)]
    {
        text.eq_ignore_ascii_case("nul") || text.eq_ignore_ascii_case(r"\\.\nul")
    }
    #[cfg(not(windows))]
    {
        text == "/dev/null"
    }
}

fn admit_local_path(path: &Path) -> bool {
    let Some(text) = path.to_str() else {
        return false;
    };
    #[cfg(not(windows))]
    if text.starts_with("//") {
        return false;
    }
    crate::fs_util::paths::local_absolute(text)
}

fn is_rejected_raw_path(raw: &str) -> bool {
    if raw.is_empty() || raw.contains('\0') || raw.starts_with("//") || raw.starts_with("\\\\") {
        return true;
    }
    #[cfg(windows)]
    {
        if raw.starts_with('/') || raw.starts_with('\\') {
            return true;
        }
        let b = raw.as_bytes();
        if b.get(1) == Some(&b':') {
            let valid_drive =
                b.len() >= 3 && b[0].is_ascii_alphabetic() && matches!(b[2], b'/' | b'\\') && !raw[2..].contains(':');
            if !valid_drive {
                return true;
            }
        } else if raw.contains(':') {
            return true;
        }
    }
    false
}

fn is_raw_absolute(raw: &str) -> bool {
    #[cfg(windows)]
    {
        let b = raw.as_bytes();
        b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'/' | b'\\')
    }
    #[cfg(not(windows))]
    {
        raw.starts_with('/')
    }
}

fn push_system_prefixes(found: &mut Vec<PathBuf>, candidate: &Path) {
    if let Some(prefix) = candidate.parent().and_then(Path::parent) {
        let mut add = |path: PathBuf| {
            if admit_local_path(&path) && !found.contains(&path) {
                found.push(path);
            }
        };
        add(prefix.join("etc").join("gitconfig"));
        #[cfg(windows)]
        {
            add(prefix.join("mingw64").join("etc").join("gitconfig"));
            add(prefix.join("clangarm64").join("etc").join("gitconfig"));
            // Under Git Bash / MSYS2 (`...\Git\mingw64\bin\git.exe`, `...\Git\clangarm64\bin\git.exe`),
            // `prefix` is the subsystem folder and Git's system config sits one level higher at `<Git>\etc\gitconfig`.
            if let Some(root) = prefix.parent() {
                add(root.join("etc").join("gitconfig"));
            }
        }
    }
}

fn default_system_config_paths() -> Vec<PathBuf> {
    static GIT_SYSTEM_PATHS: OnceLock<Vec<PathBuf>> = OnceLock::new();
    GIT_SYSTEM_PATHS
        .get_or_init(|| {
            let mut found = Vec::new();
            #[cfg(not(windows))]
            found.push(PathBuf::from("/etc/gitconfig"));
            if let Some(path_env) = std::env::var_os("PATH") {
                let exe = if cfg!(windows) { "git.exe" } else { "git" };
                for dir in std::env::split_paths(&path_env) {
                    let candidate = dir.join(exe);
                    if candidate.is_file() {
                        push_system_prefixes(&mut found, &candidate);
                        if let Ok(resolved) = dunce::canonicalize(&candidate) {
                            push_system_prefixes(&mut found, &resolved);
                        }
                        break;
                    }
                }
            }
            found
        })
        .clone()
}

pub(crate) fn candidate_config_paths(common: &Path, admin: &Path, env: &ConfigEnvSnapshot) -> Option<Vec<PathBuf>> {
    let mut paths = BTreeSet::new();
    let mut insert_admitted = |path: PathBuf| -> Option<()> {
        if !admit_local_path(&path) {
            return None;
        }
        paths.insert(path);
        Some(())
    };
    insert_admitted(common.join("config"))?;
    insert_admitted(admin.join("config.worktree"))?;

    if !env.no_system() {
        match env.system.as_deref() {
            Some(val) if val.is_empty() => {}
            Some(val) => {
                let path = PathBuf::from(val);
                if !is_null_device(&path) {
                    insert_admitted(path)?;
                }
            }
            None => {
                for path in default_system_config_paths() {
                    insert_admitted(path)?;
                }
                #[cfg(windows)]
                if let Some(program_data) = env.program_data.as_deref().filter(|v| !v.is_empty()) {
                    insert_admitted(PathBuf::from(program_data).join("Git").join("config"))?;
                }
            }
        }
    }

    match env.global.as_deref() {
        Some(val) if val.is_empty() => {}
        Some(val) => {
            let path = PathBuf::from(val);
            if !is_null_device(&path) {
                insert_admitted(path)?;
            }
        }
        None => {
            let homes = env.home_dirs();
            if homes.is_empty() {
                return None;
            }
            if let Some(xdg) = env.xdg_config_home.as_deref().filter(|v| !v.is_empty()) {
                insert_admitted(PathBuf::from(xdg).join("git").join("config"))?;
            } else {
                for home in &homes {
                    insert_admitted(home.join(".config").join("git").join("config"))?;
                }
            }
            for home in homes {
                insert_admitted(home.join(".gitconfig"))?;
            }
        }
    }

    Some(paths.into_iter().collect())
}

pub(crate) fn stamp_all(paths: &[PathBuf]) -> Option<BTreeMap<PathBuf, Option<ConfigStamp>>> {
    let mut out = BTreeMap::new();
    for path in paths {
        if !admit_local_path(path) {
            return None;
        }
        let stamp = config_stamp_unchecked(path)?;
        out.insert(path.clone(), stamp);
    }
    Some(out)
}

pub(crate) fn stamps_match(expected: &[(PathBuf, Option<ConfigStamp>)]) -> bool {
    expected.iter().all(|(path, stamp)| admit_local_path(path) && config_stamp_unchecked(path).as_ref() == Some(stamp))
}

pub(crate) fn resolve_origin_path(root: &Path, raw: &str) -> Option<PathBuf> {
    if is_rejected_raw_path(raw) {
        return None;
    }
    let resolved = if is_raw_absolute(raw) { PathBuf::from(raw) } else { root.join(raw) };
    admit_local_path(&resolved).then_some(resolved)
}

pub(crate) fn resolve_include_target(origin: Option<&Path>, value: &str, env: &ConfigEnvSnapshot) -> Option<PathBuf> {
    if value.is_empty() || value.contains('\0') {
        return None;
    }
    if let Some(rest) = value.strip_prefix("~/").or_else(|| {
        #[cfg(windows)]
        {
            value.strip_prefix(r"~\")
        }
        #[cfg(not(windows))]
        {
            None
        }
    }) {
        if rest.starts_with('/') || rest.starts_with('\\') || is_raw_absolute(rest) || is_rejected_raw_path(rest) {
            return None;
        }
        let resolved = env.tilde_home()?.join(rest);
        return admit_local_path(&resolved).then_some(resolved);
    }
    if value.starts_with('~') || is_rejected_raw_path(value) {
        return None;
    }
    if is_raw_absolute(value) {
        let resolved = PathBuf::from(value);
        return admit_local_path(&resolved).then_some(resolved);
    }
    let origin = origin?;
    if !admit_local_path(origin) {
        return None;
    }
    // Avoid ambiguity when a relative include sits inside a symlinked config file.
    if std::fs::symlink_metadata(origin).ok()?.file_type().is_symlink() {
        return None;
    }
    let resolved = origin.parent()?.join(value);
    admit_local_path(&resolved).then_some(resolved)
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

pub(crate) fn include_if_condition_is_watch_safe(key: &str) -> bool {
    let Some(cond) = key.strip_prefix("includeif.").and_then(|rest| rest.strip_suffix(".path")) else {
        return false;
    };
    cond.starts_with("gitdir:") || cond.starts_with("gitdir/i:") || cond.starts_with("hasconfig:remote.*.url:")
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
