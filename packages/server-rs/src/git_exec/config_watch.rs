//! Pure Git layout discovery, configuration environment snapshots, and file-stamp helpers
//! shared by `git_exec::config_guard` and `worktrees::inventory`.
use crate::fs_util;
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    io::Read,
    path::{Path, PathBuf},
    sync::OnceLock,
};

#[derive(Clone, Debug, Hash, PartialEq)]
pub(crate) struct MetaStamp {
    modified: std::time::SystemTime,
    len: u64,
    #[cfg(unix)]
    extra: (u64, u64, i64, i64),
    #[cfg(windows)]
    extra: (u64, u64, u32),
}

pub(crate) fn meta_stamp(meta: &std::fs::Metadata) -> Option<MetaStamp> {
    #[cfg(unix)]
    let extra = {
        use std::os::unix::fs::MetadataExt;
        (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec())
    };
    #[cfg(windows)]
    let extra = {
        use std::os::windows::fs::MetadataExt;
        (meta.last_write_time(), meta.creation_time(), meta.file_attributes())
    };
    Some(MetaStamp { modified: meta.modified().ok()?, len: meta.len(), extra })
}

#[derive(Clone, Debug, Hash, PartialEq)]
pub(crate) struct ConfigStamp {
    entry: MetaStamp,
    identity: Option<String>,
    target: Option<(PathBuf, MetaStamp, String)>,
}

fn file_identity_stamp(path: &Path) -> Option<String> {
    // On Unix, `meta_stamp` already captures `(dev, ino, ctime, ctime_nsec)` from `lstat`/`stat`
    // without opening the file, so a replaced POSIX FIFO can never stall an open() call.
    #[cfg(unix)]
    {
        let _ = path;
        Some(String::new())
    }
    #[cfg(not(unix))]
    {
        fs_util::host_identity(path).ok()
    }
}

pub(crate) fn config_stamp_unchecked(path: &Path) -> Option<Option<ConfigStamp>> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Some(Some(ConfigStamp {
            entry: meta_stamp(&meta)?,
            identity: Some(file_identity_stamp(path)?),
            target: None,
        })),
        Ok(meta) if meta.file_type().is_symlink() => {
            let entry = meta_stamp(&meta)?;
            // Represent a dangling config symlink (e.g. unused `config.worktree`) with `target: None`
            // rather than failing the inventory scan (TS `git-worktrees.ts:72-85`).
            match fs_util::paths::canonicalize(path) {
                Ok(real) => match std::fs::metadata(&real) {
                    Ok(target_meta) if target_meta.is_file() => {
                        let id = file_identity_stamp(&real)?;
                        Some(Some(ConfigStamp {
                            entry,
                            identity: None,
                            target: Some((real, meta_stamp(&target_meta)?, id)),
                        }))
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        Some(Some(ConfigStamp { entry, identity: None, target: None }))
                    }
                    _ => None,
                },
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    Some(Some(ConfigStamp { entry, identity: None, target: None }))
                }
                Err(_) => None,
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(None),
        _ => None,
    }
}

pub(crate) fn small(path: &Path) -> Option<Vec<u8>> {
    std::fs::symlink_metadata(path).ok().filter(|m| m.is_file() && m.len() <= 4096)?;
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NONBLOCK);
    }
    let file = opts.open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > 4096 {
        return None;
    }
    let mut value = Vec::new();
    file.take(4097).read_to_end(&mut value).ok()?;
    (value.len() <= 4096).then_some(value)
}

#[cfg(windows)]
fn is_local_git_target(anchor: &Path, text: &str) -> bool {
    if text.is_empty() || text.len() > 32_768 || text.contains('\0') {
        return false;
    }
    let b = text.as_bytes();
    let sep = |c: u8| c == b'\\' || c == b'/';
    if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && sep(b[2]) && !text[2..].contains(':') {
        return true;
    }
    fs_util::paths::unc_share_absolute(text) && fs_util::paths::same_unc_share(anchor, Path::new(text))
}

/// Normalizes and validates a Git pointer target (`gitdir:`, `commondir`, `admin/gitdir`) against
/// `anchor` before any filesystem I/O, refusing device/verbatim prefixes, drive-relative paths,
/// and cross-share UNC targets while admitting Git for Windows `//server/share/…` on the same share.
pub(crate) fn resolve_git_pointer(anchor: &Path, raw: &str) -> Option<PathBuf> {
    let normalized = fs_util::paths::normalize_git_output(raw);
    let text = normalized.as_ref();
    if text.is_empty() || text.len() > 32_768 || text.contains('\0') {
        return None;
    }
    #[cfg(windows)]
    {
        let b = text.as_bytes();
        if b.starts_with(b"//")
            || b.starts_with(b"\\/")
            || b.starts_with(b"/\\")
            || b.starts_with(b"\\??\\")
            || b.starts_with(b"\\\\.\\")
            || b.starts_with(b"\\\\?\\")
        {
            return None;
        }
        if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
            return is_local_git_target(anchor, text).then(|| PathBuf::from(text));
        }
        if b.starts_with(b"\\\\") {
            return is_local_git_target(anchor, text).then(|| PathBuf::from(text));
        }
        if b[0] == b'\\' || b[0] == b'/' || text.contains(':') {
            return None;
        }
        Some(anchor.join(text))
    }
    #[cfg(not(windows))]
    {
        if text.starts_with("\\\\") {
            return None;
        }
        let p = Path::new(text);
        Some(if p.is_absolute() { p.to_path_buf() } else { anchor.join(p) })
    }
}

fn physical_dir(scope: &Path, anchor: &Path, s: &str) -> Option<PathBuf> {
    if !fs_util::paths::admits_for(scope, anchor, s) {
        return None;
    }
    let path = crate::bench::checked_fixture_path(Path::new(s)).ok()?;
    let real = fs_util::paths::canonicalize(path).ok().filter(|p| p.is_dir())?;
    fs_util::paths::admits_canonical(scope, anchor, &real).then_some(real)
}

pub(crate) fn locate_git_layout(path: &Path, exact_root: bool) -> Option<(PathBuf, PathBuf, PathBuf)> {
    let mut cur = fs_util::paths::canonicalize(crate::bench::checked_fixture_path(path).ok()?).ok()?;
    if exact_root && cur != path {
        return None;
    }
    loop {
        let marker = cur.join(".git");
        // Keep this filesystem walk in the same scope as Git's fixture ceiling.
        crate::bench::checked_fixture_path(&marker).ok()?;
        match std::fs::symlink_metadata(&marker) {
            Ok(meta) if meta.is_dir() || meta.file_type().is_symlink() && std::fs::metadata(&marker).ok()?.is_dir() => {
                let common = fs_util::paths::canonicalize(&marker).ok()?;
                return Some((cur, common.clone(), common));
            }
            Ok(meta) if meta.is_file() => {
                let bytes = small(&marker)?;
                let gitdir = std::str::from_utf8(&bytes)
                    .ok()
                    .and_then(|t| t.trim_end().strip_prefix("gitdir: "))
                    .filter(|s| !s.is_empty())?;
                let admin_path = resolve_git_pointer(&cur, gitdir)?;
                let checked = |anchor: &Path, path: &Path| {
                    if !crate::bench::isolated_opencode() {
                        return fs_util::paths::canonicalize(path).ok();
                    }
                    let normalized = fs_util::node_path::Style::host().normalize(path.to_str()?);
                    physical_dir(Path::new(""), anchor, &normalized)
                };
                let admin = checked(&cur, &admin_path)?;
                let common_marker = admin.join("commondir");
                let common = if std::fs::symlink_metadata(&common_marker)
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                {
                    // A standalone Git directory has no `commondir` marker.
                    admin.clone()
                } else if let Some(cb) = small(&common_marker) {
                    let ct = std::str::from_utf8(&cb).ok()?.trim_end();
                    let common_path = resolve_git_pointer(&admin, ct)?;
                    checked(&admin, &common_path)?
                } else {
                    admin.clone()
                };
                return Some((cur, common, admin));
            }
            _ => {}
        }
        if exact_root || !cur.pop() {
            return None;
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ConfigEnvSnapshot {
    pub(crate) global: Option<OsString>,
    pub(crate) system: Option<OsString>,
    pub(crate) no_system: Option<OsString>,
    pub(crate) home: Option<OsString>,
    pub(crate) user_profile: Option<OsString>,
    pub(crate) home_drive: Option<OsString>,
    pub(crate) home_path: Option<OsString>,
    pub(crate) xdg_config_home: Option<OsString>,
    pub(crate) program_data: Option<OsString>,
    pub(crate) hooks: &'static str,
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
            hooks: super::hooks(),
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

pub(crate) fn admit_local_path(path: &Path) -> bool {
    let Some(text) = path.to_str() else {
        return false;
    };
    #[cfg(not(windows))]
    if text.starts_with("//") {
        return false;
    }
    fs_util::paths::local_absolute(text)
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

pub(crate) fn push_system_prefixes(found: &mut Vec<PathBuf>, candidate: &Path) {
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
        // Apple's Git also reads the file bundled with its developer tools, even when
        // `GIT_CONFIG_SYSTEM` is set. Limits: tools installed elsewhere are not pre-stamped, and
        // switching tools with `xcode-select` while the server runs is not detected.
        #[cfg(target_os = "macos")]
        for tools in ["/Library/Developer/CommandLineTools", "/Applications/Xcode.app/Contents/Developer"] {
            insert_admitted(Path::new(tools).join("usr/share/git-core/gitconfig"))?;
        }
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

pub(crate) fn include_if_condition_is_watch_safe(key: &str) -> bool {
    let Some(cond) = key.strip_prefix("includeif.").and_then(|rest| rest.strip_suffix(".path")) else {
        return false;
    };
    cond.starts_with("gitdir:") || cond.starts_with("gitdir/i:") || cond.starts_with("hasconfig:remote.*.url:")
}
