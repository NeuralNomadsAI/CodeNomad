//! Effective Git configuration snapshot, file-stamp verification, and narrow `includeIf` inspection.
mod parse;

use super::layout::{ConfigStamp, config_stamp_unchecked, inventory_read};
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
struct ConfigEnvSnapshot {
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
    fn current() -> Self {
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

struct ConfigWatch {
    env: ConfigEnvSnapshot,
    files: Vec<(PathBuf, Option<ConfigStamp>)>,
}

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

    pub(super) async fn load(root: &Path, common: &Path, admin: &Path) -> Result<Self, Error> {
        let env = ConfigEnvSnapshot::current();
        let base_paths = candidate_config_paths(common, admin, &env);
        let pre_stamps = match base_paths.clone() {
            Some(paths) => inventory_read(move || stamp_all(&paths)).await.map_err(|_| native_error())?,
            None => None,
        };
        let raw = raw_effective_config(root).await?;
        let root_owned = root.to_path_buf();
        let analyzed = inventory_read(move || analyze_config(&root_owned, raw, env, base_paths, pre_stamps))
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
    .map_err(|_| native_error())?;
    output.ok().map(|valid| valid.text()).map_err(|_| native_error())
}

fn is_null_device(path: &Path) -> bool {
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

fn default_system_config_paths(env: &ConfigEnvSnapshot) -> Vec<PathBuf> {
    static GIT_SYSTEM_PATHS: OnceLock<Vec<PathBuf>> = OnceLock::new();
    let mut paths = GIT_SYSTEM_PATHS
        .get_or_init(|| {
            let mut found = Vec::new();
            #[cfg(not(windows))]
            found.push(PathBuf::from("/etc/gitconfig"));
            if let Some(path_env) = std::env::var_os("PATH") {
                let exe = if cfg!(windows) { "git.exe" } else { "git" };
                for dir in std::env::split_paths(&path_env) {
                    let candidate = dir.join(exe);
                    if candidate.is_file() {
                        let resolved = dunce::canonicalize(&candidate).unwrap_or(candidate);
                        if let Some(prefix) = resolved.parent().and_then(Path::parent) {
                            let etc = prefix.join("etc").join("gitconfig");
                            if !found.contains(&etc) {
                                found.push(etc);
                            }
                            #[cfg(windows)]
                            {
                                let mingw = prefix.join("mingw64").join("etc").join("gitconfig");
                                if !found.contains(&mingw) {
                                    found.push(mingw);
                                }
                            }
                        }
                        break;
                    }
                }
            }
            found
        })
        .clone();
    #[cfg(windows)]
    if let Some(program_data) = env.program_data.as_deref().filter(|v| !v.is_empty()) {
        let pd = PathBuf::from(program_data).join("Git").join("config");
        if !paths.contains(&pd) {
            paths.push(pd);
        }
    }
    let _ = env;
    paths
}

fn candidate_config_paths(common: &Path, admin: &Path, env: &ConfigEnvSnapshot) -> Option<Vec<PathBuf>> {
    let mut paths = BTreeSet::new();
    paths.insert(common.join("config"));
    paths.insert(admin.join("config.worktree"));

    if !env.no_system() {
        match env.system.as_deref() {
            Some(val) if val.is_empty() => {}
            Some(val) => {
                let path = PathBuf::from(val);
                if !is_null_device(&path) {
                    paths.insert(path);
                }
            }
            None => {
                for path in default_system_config_paths(env) {
                    paths.insert(path);
                }
            }
        }
    }

    match env.global.as_deref() {
        Some(val) if val.is_empty() => {}
        Some(val) => {
            let path = PathBuf::from(val);
            if !is_null_device(&path) {
                paths.insert(path);
            }
        }
        None => {
            let homes = env.home_dirs();
            if homes.is_empty() {
                return None;
            }
            if let Some(xdg) = env.xdg_config_home.as_deref().filter(|v| !v.is_empty()) {
                paths.insert(PathBuf::from(xdg).join("git").join("config"));
            } else {
                for home in &homes {
                    paths.insert(home.join(".config").join("git").join("config"));
                }
            }
            for home in homes {
                paths.insert(home.join(".gitconfig"));
            }
        }
    }

    Some(paths.into_iter().collect())
}

fn stamp_all(paths: &[PathBuf]) -> Option<BTreeMap<PathBuf, Option<ConfigStamp>>> {
    let mut out = BTreeMap::new();
    for path in paths {
        let stamp = config_stamp_unchecked(path)?;
        out.insert(path.clone(), stamp);
    }
    Some(out)
}

fn stamps_match(expected: &[(PathBuf, Option<ConfigStamp>)]) -> bool {
    expected.iter().all(|(path, stamp)| config_stamp_unchecked(path).as_ref() == Some(stamp))
}

fn resolve_origin_path(root: &Path, raw: &str) -> PathBuf {
    let path = Path::new(raw);
    if path.is_absolute() { path.to_path_buf() } else { root.join(path) }
}

fn resolve_include_target(origin: Option<&Path>, value: &str, env: &ConfigEnvSnapshot) -> Option<PathBuf> {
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
        return Some(env.tilde_home()?.join(rest));
    }
    if value.starts_with('~') {
        return None;
    }
    let path = Path::new(value);
    if path.is_absolute() {
        return Some(path.to_path_buf());
    }
    let origin = origin?;
    // Avoid ambiguity when a relative include sits inside a symlinked config file.
    if std::fs::symlink_metadata(origin).ok()?.file_type().is_symlink() {
        return None;
    }
    Some(origin.parent()?.join(path))
}

fn read_bounded_config_file(path: &Path) -> Option<Vec<u8>> {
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
            let resolved = resolve_origin_path(root, file_path);
            if !is_null_device(&resolved) {
                watched_paths.insert(resolved.clone());
            }
            Some(resolved)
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
            match resolve_include_target(origin_path.as_deref(), value, &env) {
                Some(target) => {
                    if !is_null_device(&target) {
                        watched_paths.insert(target);
                    }
                }
                None => watch_ok = false,
            }
        } else if key.starts_with("includeif.") {
            if key.ends_with(".path")
                && let Some(target) = resolve_include_target(origin_path.as_deref(), value, &env)
            {
                if is_null_device(&target) {
                    // Including the null device is empty and cannot set topology keys.
                } else {
                    watched_paths.insert(target.clone());
                    include_if_targets.insert(target);
                }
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
                break;
            };
            let Some(bytes) = read_bounded_config_file(target) else {
                verifier = RootVerifier::Git;
                break;
            };
            let Some(Some(after)) = config_stamp_unchecked(target) else {
                verifier = RootVerifier::Git;
                watch_ok = false;
                break;
            };
            if before != after || !include_if_file_is_topology_safe(&bytes) {
                verifier = RootVerifier::Git;
                if before != after {
                    watch_ok = false;
                }
                break;
            }
            include_if_files.push((target.clone(), Some(before)));
        }
    }
    if matches!(verifier, RootVerifier::Git) {
        include_if_files.clear();
    }

    let watch = if watch_ok {
        let all_paths: Vec<PathBuf> = watched_paths.into_iter().collect();
        stamp_all(&all_paths).and_then(|post| {
            let pre_clean =
                pre_stamps.as_ref().is_some_and(|pre| pre.iter().all(|(path, stamp)| post.get(path) == Some(stamp)));
            let inc_clean = include_if_files.iter().all(|(path, stamp)| post.get(path) == Some(stamp));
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
