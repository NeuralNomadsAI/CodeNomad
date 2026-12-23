//! Versioned, atomic staging of the Linux AppImage server payload (`codenomad-rs`, `public/`,
//! `plugins/`) into `<canonical XDG data>/CodeNomad/server/versions/<key>/` so the login-start
//! systemd unit keeps a stable, complete server payload across AppImage mounts, moves, and updates.

use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Write},
    path::{Component, Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use sha2::{Digest, Sha256};

#[cfg(test)]
#[path = "appimage_stage_tests.rs"]
mod tests;

const SERVER_BIN_NAME: &str = "codenomad-rs";
const COMPLETE_MARKER: &str = ".complete";
const STAGE_LOCK: &str = ".stage.lock";
const VERSION_DIR_PREFIX: &str = "v-";
const TEMP_DIR_PREFIX: &str = ".tmp-";
const BROKEN_DIR_PREFIX: &str = ".broken-";
const LOCK_TIMEOUT: Duration = Duration::from_secs(15);
const LOCK_POLL_INTERVAL: Duration = Duration::from_millis(50);
const SERVER_UNIT_DESCRIPTION: &str = "Description=CodeNomad: start CodeNomad server at login\n";

/// Cross-process exclusive lock guarding `stage -> install/remove unit -> cleanup`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) struct StageGuard {
    _file: File,
    pub(super) base: PathBuf,
    pub(super) versions_dir: PathBuf,
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
impl StageGuard {
    pub(super) fn acquire_default() -> io::Result<Self> {
        Self::acquire(std::env::var_os("XDG_DATA_HOME").as_deref(), std::env::var_os("HOME").as_deref(), LOCK_TIMEOUT)
    }

    pub(super) fn acquire(xdg_data_home: Option<&OsStr>, home: Option<&OsStr>, timeout: Duration) -> io::Result<Self> {
        let base = xdg_data_root(xdg_data_home, home, true)?;
        let app_dir = base.join("CodeNomad");
        ensure_dir(&app_dir, false)?;
        let server_dir = app_dir.join("server");
        ensure_dir(&server_dir, true)?;
        let versions_dir = server_dir.join("versions");
        ensure_dir(&versions_dir, true)?;
        let file = acquire_stage_lock(&server_dir, timeout)?;
        Ok(Self { _file: file, base, versions_dir })
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn stage_payload_in(exe: &Path, versions_dir: &Path) -> io::Result<PathBuf> {
    stage_payload_locked_with(exe, versions_dir, default_path_in_use)
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn cleanup_unused_in(base: &Path, unit_file: Option<&Path>, active_exe: Option<&Path>) -> io::Result<()> {
    cleanup_unused_locked_with(base, unit_file, active_exe, default_path_in_use)
}

/// True only when `exe` lives inside a canonical, absolute, non-root `APPDIR` or under a known
/// AppImage temporary mount/extraction prefix. An inherited `APPIMAGE` variable does not count.
pub(super) fn is_appimage_exe(exe: &Path, appdir_env: Option<&OsStr>) -> bool {
    let canonical_exe = dunce::canonicalize(exe).unwrap_or_else(|_| exe.to_path_buf());
    if let Some(appdir) = appdir_env.filter(|v| !v.is_empty()).map(PathBuf::from)
        && appdir.is_absolute()
        && !appdir.components().any(|c| matches!(c, Component::ParentDir))
        && let Ok(canonical_appdir) = dunce::canonicalize(&appdir)
        && canonical_appdir.parent().is_some()
        && fs::metadata(&canonical_appdir).is_ok_and(|m| m.is_dir())
        && canonical_exe.starts_with(&canonical_appdir)
    {
        return true;
    }
    let lossy = canonical_exe.to_string_lossy();
    lossy.starts_with("/tmp/.mount_") || lossy.starts_with("/tmp/appimage_extracted_")
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn is_staged_exe(exe: &Path, xdg_data_home: Option<&OsStr>, home: Option<&OsStr>) -> bool {
    let Ok(base) = xdg_data_root(xdg_data_home, home, false) else { return false };
    let canonical_exe = dunce::canonicalize(exe).unwrap_or_else(|_| exe.to_path_buf());
    let versions_dir = base.join("CodeNomad").join("server").join("versions");
    canonical_exe.file_name() == Some(OsStr::new(SERVER_BIN_NAME))
        && canonical_exe.parent().and_then(Path::parent) == Some(versions_dir.as_path())
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn needs_stage_lock(
    exe: &Path,
    appdir: Option<&OsStr>,
    xdg: Option<&OsStr>,
    home: Option<&OsStr>,
    include_existing_root: bool,
) -> bool {
    is_appimage_exe(exe, appdir)
        || is_staged_exe(exe, xdg, home)
        || (include_existing_root
            && xdg_data_root(xdg, home, false).is_ok_and(|b| is_plain_dir(&b.join("CodeNomad").join("server"))))
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn default_systemd_unit_file(home: Option<&OsStr>, unit_name: &str) -> Option<PathBuf> {
    let home = home.filter(|v| !v.is_empty()).map(PathBuf::from).filter(|p| p.is_absolute())?;
    Some(home.join(".config").join("systemd").join("user").join(unit_name))
}

fn is_plain_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| !m.file_type().is_symlink() && m.is_dir())
}

fn is_plain_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| !m.file_type().is_symlink() && m.is_file())
}

fn xdg_data_root(xdg_data_home: Option<&OsStr>, home: Option<&OsStr>, create: bool) -> io::Result<PathBuf> {
    let raw = xdg_data_home
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            home.filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|h| h.join(".local").join("share"))
        })
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "XDG data directory unavailable"))?;
    if create {
        fs::create_dir_all(&raw)?;
    }
    dunce::canonicalize(&raw)
}

struct PayloadManifest {
    exe: PathBuf,
    public_dir: PathBuf,
    plugins_dir: PathBuf,
    public_files: Vec<PathBuf>,
    plugins_files: Vec<PathBuf>,
    fingerprint: String,
    version_key: String,
}

impl PayloadManifest {
    fn inspect(exe: &Path) -> io::Result<Self> {
        if !is_plain_file(exe) {
            return Err(io::Error::other("AppImage server executable is not a regular file"));
        }
        let exe_dir = exe.parent().ok_or_else(|| io::Error::other("AppImage server executable has no parent"))?;
        let public_dir = exe_dir.join("public");
        let plugins_dir = exe_dir.join("plugins");
        if !is_plain_dir(&public_dir)
            || !is_plain_file(&public_dir.join("index.html"))
            || !is_plain_dir(&plugins_dir)
            || !is_plain_file(&plugins_dir.join("codenomad").join("plugin.mjs"))
        {
            return Err(io::Error::other("AppImage payload is missing public/ or plugins/"));
        }

        let (mut public_files, mut plugins_files) = (Vec::new(), Vec::new());
        collect_tree(&public_dir, Path::new(""), &mut public_files)?;
        collect_tree(&plugins_dir, Path::new(""), &mut plugins_files)?;

        let mut hasher = Sha256::new();
        hash_file(&mut hasher, SERVER_BIN_NAME, exe)?;
        for (prefix, root, files) in [("plugins", &plugins_dir, &plugins_files), ("public", &public_dir, &public_files)]
        {
            for rel in files {
                let posix = rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
                hash_file(&mut hasher, &format!("{prefix}/{posix}"), &root.join(rel))?;
            }
        }
        let fingerprint: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
        let version_key = format!("{VERSION_DIR_PREFIX}{}", &fingerprint[..32]);
        Ok(Self {
            exe: exe.to_path_buf(),
            public_dir,
            plugins_dir,
            public_files,
            plugins_files,
            fingerprint,
            version_key,
        })
    }
}

fn collect_tree(root: &Path, rel: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    let current = if rel.as_os_str().is_empty() { root.to_path_buf() } else { root.join(rel) };
    let mut entries: Vec<_> = fs::read_dir(&current)?.collect::<io::Result<Vec<_>>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name();
        let child_rel = if rel.as_os_str().is_empty() { PathBuf::from(&name) } else { rel.join(&name) };
        let meta = fs::symlink_metadata(current.join(&name))?;
        if meta.file_type().is_symlink() {
            return Err(io::Error::other(format!("Refusing symlink in payload: {}", child_rel.display())));
        } else if meta.is_dir() {
            collect_tree(root, &child_rel, out)?;
        } else if meta.is_file() {
            out.push(child_rel);
        } else {
            return Err(io::Error::other(format!("Refusing special file in payload: {}", child_rel.display())));
        }
    }
    Ok(())
}

fn open_nofollow(path: &Path, write: bool, create: bool, create_new: bool, mode: u32) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(!create_new).write(write).create(create && !create_new).create_new(create_new);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
        if write {
            options.mode(mode);
        }
    }
    #[cfg(not(unix))]
    let _ = mode;
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other(format!("Not a regular file: {}", path.display())));
    }
    Ok(file)
}

fn hash_file(hasher: &mut Sha256, label: &str, path: &Path) -> io::Result<()> {
    let mut file = open_nofollow(path, false, false, false, 0)?;
    hasher.update(b"F\0");
    hasher.update(label.as_bytes());
    hasher.update(b"\0");
    let total = io::copy(&mut file, hasher)?;
    hasher.update(b"\0");
    hasher.update(total.to_le_bytes());
    Ok(())
}

fn set_mode(path: &Path, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    let _ = (path, mode);
}

fn ensure_dir(path: &Path, enforce_private: bool) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if !meta.file_type().is_symlink() && meta.is_dir() => {
            if enforce_private {
                set_mode(path, 0o700);
            }
            Ok(())
        }
        Ok(_) => Err(io::Error::other(format!("Refusing symlink or non-directory: {}", path.display()))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            #[cfg_attr(not(unix), allow(unused_mut))]
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            match builder.create(path) {
                Ok(()) => {
                    set_mode(path, 0o700);
                    Ok(())
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => ensure_dir(path, enforce_private),
                Err(e) => Err(e),
            }
        }
        Err(e) => Err(e),
    }
}

fn acquire_stage_lock(server_dir: &Path, timeout: Duration) -> io::Result<File> {
    let lock_path = server_dir.join(STAGE_LOCK);
    if fs::symlink_metadata(&lock_path).is_ok_and(|m| m.file_type().is_symlink() || !m.is_file()) {
        return Err(io::Error::other("Refusing symlink or non-file staging lock"));
    }
    let file = open_nofollow(&lock_path, true, true, false, 0o600)?;
    let deadline = Instant::now() + timeout;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => thread::sleep(LOCK_POLL_INTERVAL),
            Err(TryLockError::WouldBlock) => {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "Timed out waiting for AppImage staging lock"));
            }
            Err(TryLockError::Error(err)) => return Err(err),
        }
    }
}

fn contains_any_symlink(dir: &Path) -> io::Result<bool> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() || (meta.is_dir() && contains_any_symlink(&path)?) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn is_complete_staged_payload(dir: &Path, expected_fingerprint: &str) -> bool {
    let marker = dir.join(COMPLETE_MARKER);
    fs::symlink_metadata(&marker).is_ok_and(|m| !m.file_type().is_symlink() && m.is_file() && m.len() <= 256)
        && fs::read_to_string(&marker).ok().is_some_and(|t| t.trim() == expected_fingerprint)
        && PayloadManifest::inspect(&dir.join(SERVER_BIN_NAME))
            .ok()
            .is_some_and(|staged| staged.fingerprint == expected_fingerprint)
}

fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    File::open(dir)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

fn copy_file_synced(src: &Path, dst: &Path, mode: u32) -> io::Result<()> {
    let mut reader = open_nofollow(src, false, false, false, 0)?;
    let mut writer = open_nofollow(dst, true, false, true, mode)?;
    io::copy(&mut reader, &mut writer)?;
    writer.sync_all()?;
    set_mode(dst, mode);
    Ok(())
}

fn copy_tree_synced(src_root: &Path, dst_root: &Path, files: &[PathBuf]) -> io::Result<()> {
    ensure_dir(dst_root, true)?;
    let mut dirs = vec![dst_root.to_path_buf()];
    for rel in files {
        let mut cursor = dst_root.to_path_buf();
        for component in rel.parent().into_iter().flat_map(Path::components) {
            cursor.push(component.as_os_str());
            let new = !cursor.exists();
            ensure_dir(&cursor, true)?;
            if new {
                dirs.push(cursor.clone());
            }
        }
        copy_file_synced(&src_root.join(rel), &dst_root.join(rel), 0o600)?;
    }
    for dir in dirs.into_iter().rev() {
        sync_dir(&dir)?;
    }
    Ok(())
}

fn populate_temp_dir(tmp_dir: &Path, payload: &PayloadManifest) -> io::Result<()> {
    ensure_dir(tmp_dir, true)?;
    copy_file_synced(&payload.exe, &tmp_dir.join(SERVER_BIN_NAME), 0o700)?;
    copy_tree_synced(&payload.public_dir, &tmp_dir.join("public"), &payload.public_files)?;
    copy_tree_synced(&payload.plugins_dir, &tmp_dir.join("plugins"), &payload.plugins_files)?;
    let marker = tmp_dir.join(COMPLETE_MARKER);
    let mut file = open_nofollow(&marker, true, false, true, 0o600)?;
    file.write_all(format!("{}\n", payload.fingerprint).as_bytes())?;
    file.sync_all()?;
    set_mode(&marker, 0o600);
    sync_dir(tmp_dir)
}

fn remove_stale_temp_entries(versions_dir: &Path) {
    let Ok(entries) = fs::read_dir(versions_dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with(TEMP_DIR_PREFIX) && !name.starts_with(BROKEN_DIR_PREFIX) {
            continue;
        }
        let path = entry.path();
        if let Ok(meta) = fs::symlink_metadata(&path)
            && !meta.file_type().is_symlink()
        {
            let _ = if meta.is_dir() { fs::remove_dir_all(&path) } else { fs::remove_file(&path) };
        }
    }
}

fn stage_payload_locked_with(
    exe: &Path,
    versions_dir: &Path,
    is_in_use: impl Fn(&Path) -> bool,
) -> io::Result<PathBuf> {
    let payload = PayloadManifest::inspect(exe)?;
    ensure_dir(versions_dir, true)?;
    remove_stale_temp_entries(versions_dir);

    let target_dir = versions_dir.join(&payload.version_key);
    let mut replace_incomplete = false;
    match fs::symlink_metadata(&target_dir) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() || contains_any_symlink(&target_dir)? => {
            return Err(io::Error::other("Refusing symlink or invalid staged version target"));
        }
        Ok(_) if is_complete_staged_payload(&target_dir, &payload.fingerprint) => {
            set_mode(&target_dir, 0o700);
            let staged_bin = target_dir.join(SERVER_BIN_NAME);
            set_mode(&staged_bin, 0o700);
            return Ok(staged_bin);
        }
        Ok(_) if is_in_use(&target_dir) => {
            return Err(io::Error::other("Incomplete staged version is currently in use"));
        }
        Ok(_) => replace_incomplete = true,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }

    let tmp_dir = versions_dir.join(format!("{TEMP_DIR_PREFIX}{}", uuid::Uuid::new_v4()));
    let published = populate_temp_dir(&tmp_dir, &payload).and_then(|()| {
        if !replace_incomplete {
            return fs::rename(&tmp_dir, &target_dir);
        }
        let broken = versions_dir.join(format!("{BROKEN_DIR_PREFIX}{}", uuid::Uuid::new_v4()));
        fs::rename(&target_dir, &broken)?;
        match fs::rename(&tmp_dir, &target_dir) {
            Ok(()) => {
                let _ = fs::remove_dir_all(&broken);
                Ok(())
            }
            Err(err) => {
                let _ = fs::rename(&broken, &target_dir);
                Err(err)
            }
        }
    });
    if let Err(err) = published {
        let _ = fs::remove_dir_all(&tmp_dir);
        return Err(err);
    }

    let _ = sync_dir(versions_dir);
    Ok(target_dir.join(SERVER_BIN_NAME))
}

fn parse_systemd_first_word(value: &str, allow_quotes: bool, unescape_dollar: bool) -> Option<PathBuf> {
    let trimmed = value.trim_start();
    let (quoted, mut chars) = match trimmed.strip_prefix('"') {
        Some(rest) if allow_quotes => (true, rest.chars()),
        _ => (false, trimmed.chars()),
    };
    let (mut out, mut closed) = (String::new(), !quoted);
    while let Some(ch) = chars.next() {
        match ch {
            '"' if quoted => {
                closed = true;
                break;
            }
            c if !quoted && c.is_whitespace() => break,
            '\\' if quoted => out.push(chars.next()?),
            '%' if chars.next() == Some('%') => out.push('%'),
            '%' => return None,
            '$' if unescape_dollar && chars.next() == Some('$') => out.push('$'),
            '$' if unescape_dollar => return None,
            other => out.push(other),
        }
    }
    let path = PathBuf::from(out);
    (closed && path.is_absolute()).then_some(path)
}

fn parse_owned_unit_exe(text: &str) -> Option<PathBuf> {
    if !text.contains(SERVER_UNIT_DESCRIPTION) {
        return None;
    }
    let (mut exec_path, mut cond_path) = (None, None);
    for line in text.lines() {
        if let Some(val) = line.strip_prefix("ExecStart=") {
            if exec_path.replace(parse_systemd_first_word(val, true, true)?).is_some() {
                return None;
            }
        } else if let Some(val) = line.strip_prefix("ConditionPathExists=")
            && cond_path.replace(parse_systemd_first_word(val.trim(), false, false)?).is_some()
        {
            return None;
        }
    }
    let exec = exec_path?;
    cond_path.is_none_or(|c| c == exec).then_some(exec)
}

fn canonical_path_variants(exe: &Path) -> Vec<PathBuf> {
    let mut paths = vec![exe.to_path_buf()];
    if let Ok(canon) = dunce::canonicalize(exe) {
        paths.push(canon);
    } else if let (Some(parent), Some(name)) = (exe.parent(), exe.file_name())
        && let Ok(canon_parent) = dunce::canonicalize(parent)
    {
        paths.push(canon_parent.join(name));
    }
    paths
}

/// Returns `None` when the unit file exists but cannot be read or parsed (abort cleanup).
fn read_unit_protected_exes(unit_file: Option<&Path>) -> Option<Vec<PathBuf>> {
    let Some(unit_file) = unit_file else { return Some(Vec::new()) };
    let meta = match fs::symlink_metadata(unit_file) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Some(Vec::new()),
        Err(_) => return None,
    };
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > 64 * 1024 {
        return None;
    }
    let text = fs::read_to_string(unit_file).ok()?;
    parse_owned_unit_exe(&text).map(|exe| canonical_path_variants(&exe))
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn cleanup_unused_locked_with(
    base: &Path,
    unit_file: Option<&Path>,
    active_exe: Option<&Path>,
    is_in_use: impl Fn(&Path) -> bool,
) -> io::Result<()> {
    let Some(mut keep_exes) = read_unit_protected_exes(unit_file) else {
        return Ok(());
    };
    if let Some(active) = active_exe {
        keep_exes.extend(canonical_path_variants(active));
    }
    let app_dir = base.join("CodeNomad");
    if !is_plain_dir(&app_dir) {
        return Ok(());
    }

    let versions_dir = app_dir.join("server").join("versions");
    if is_plain_dir(&versions_dir) {
        remove_stale_temp_entries(&versions_dir);
        for entry in fs::read_dir(&versions_dir)?.flatten() {
            if !entry.file_name().to_string_lossy().starts_with(VERSION_DIR_PREFIX) {
                continue;
            }
            let path = entry.path();
            if is_plain_dir(&path)
                && !keep_exes.iter().any(|exe| exe.parent() == Some(path.as_path()))
                && !is_in_use(&path)
            {
                let _ = fs::remove_dir_all(&path);
            }
        }
    }

    let legacy_dir = app_dir.join("bin");
    let legacy_bin = legacy_dir.join(SERVER_BIN_NAME);
    if is_plain_dir(&legacy_dir)
        && !keep_exes.iter().any(|exe| exe == &legacy_bin)
        && is_plain_file(&legacy_bin)
        && !is_in_use(&legacy_bin)
        && fs::remove_file(&legacy_bin).is_ok()
    {
        let _ = fs::remove_dir(&legacy_dir);
    }
    Ok(())
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn proc_exe_matches_target(link: &Path, target: &Path) -> bool {
    let stripped = link.to_str().and_then(|s| s.strip_suffix(" (deleted)")).map(Path::new).unwrap_or(link);
    stripped == target || stripped.starts_with(target)
}

#[cfg(target_os = "linux")]
fn default_path_in_use(target: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(entries) = fs::read_dir("/proc") else { return true };
    let self_uid = fs::metadata("/proc/self").ok().map(|m| m.uid());
    for entry in entries.flatten() {
        if !entry.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let proc_dir = entry.path();
        match fs::read_link(proc_dir.join("exe")) {
            Ok(link) if proc_exe_matches_target(&link, target) => return true,
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                if let (Some(uid), Ok(meta)) = (self_uid, fs::metadata(&proc_dir))
                    && meta.uid() == uid
                    && fs::read_to_string(proc_dir.join("comm")).map_or(true, |c| c.trim() == SERVER_BIN_NAME)
                {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

#[cfg(not(target_os = "linux"))]
fn default_path_in_use(_target: &Path) -> bool {
    false
}
