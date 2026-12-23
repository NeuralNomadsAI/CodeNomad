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
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) const LOCK_TIMEOUT: Duration = Duration::from_secs(45);
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const OPPORTUNISTIC_LOCK_TIMEOUT: Duration = Duration::from_secs(3);
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const CLEANUP_LOCK_TIMEOUT: Duration = Duration::from_secs(1);
const LOCK_POLL_INTERVAL: Duration = Duration::from_millis(50);
const SERVER_UNIT_DESCRIPTION: &str = "Description=CodeNomad: start CodeNomad server at login\n";
static LOGGED_LOCK_UNSUPPORTED: std::sync::Once = std::sync::Once::new();

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum GuardMode {
    Enable,
    Disable,
    Opportunistic,
}

/// Cross-process exclusive lock guarding `stage -> install/remove unit -> cleanup`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) struct StageGuard {
    _file: Option<File>,
    pub(super) base: PathBuf,
    pub(super) versions_dir: PathBuf,
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
impl StageGuard {
    pub(super) fn acquire(xdg_data_home: Option<&OsStr>, home: Option<&OsStr>, timeout: Duration) -> io::Result<Self> {
        let base = xdg_data_root(xdg_data_home, home, true)?;
        let app_dir = ensure_container_dir(&base.join("CodeNomad"), false)?;
        let server_dir = ensure_container_dir(&app_dir.join("server"), true)?;
        let versions_dir = ensure_container_dir(&server_dir.join("versions"), true)?;
        let file = acquire_stage_lock(&server_dir, timeout)?;
        Ok(Self { _file: file, base, versions_dir })
    }

    pub(super) fn has_lock(&self) -> bool {
        self._file.is_some()
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn acquire_guard_for(
    exe: &Path,
    appdir: Option<&OsStr>,
    xdg: Option<&OsStr>,
    home: Option<&OsStr>,
    mode: GuardMode,
    timeout: Duration,
) -> io::Result<Option<StageGuard>> {
    let appimage = is_appimage_exe(exe, appdir);
    let staged = !appimage && is_staged_exe(exe, xdg, home);
    if !appimage
        && !staged
        && !xdg_data_root(xdg, home, false).is_ok_and(|b| b.join("CodeNomad").join("server").is_dir())
    {
        return Ok(None);
    }
    let wait = match mode {
        GuardMode::Enable if appimage || staged => timeout,
        GuardMode::Opportunistic => timeout.min(OPPORTUNISTIC_LOCK_TIMEOUT),
        GuardMode::Enable | GuardMode::Disable => timeout.min(CLEANUP_LOCK_TIMEOUT),
    };
    let staging = appimage && mode != GuardMode::Disable;
    match StageGuard::acquire(xdg, home, wait) {
        Ok(guard) => Ok(Some(guard)),
        Err(err) if staging => Err(err),
        Err(err) if mode == GuardMode::Opportunistic && err.kind() == io::ErrorKind::TimedOut => Err(err),
        Err(err) if mode == GuardMode::Enable && staged && err.kind() == io::ErrorKind::TimedOut => Err(err),
        Err(err) => {
            eprintln!("[login-start] skipping AppImage staging cleanup: {err}");
            Ok(None)
        }
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn stage_payload_in(exe: &Path, versions_dir: &Path, has_lock: bool) -> io::Result<PathBuf> {
    stage_payload_locked_with(exe, versions_dir, has_lock, default_path_in_use)
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn cleanup_unused_in(base: &Path, unit_file: Option<&Path>, active_exe: Option<&Path>) -> io::Result<()> {
    cleanup_unused_locked_with(base, unit_file, active_exe, default_path_in_use)
}

/// Removes an unused legacy `CodeNomad/bin/codenomad-rs` for pure non-AppImage installs when no
/// `CodeNomad/server` root exists, without creating `CodeNomad/server`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn cleanup_legacy_bin_only(
    xdg: Option<&OsStr>,
    home: Option<&OsStr>,
    unit_file: Option<&Path>,
    active_exe: Option<&Path>,
) {
    let Ok(base) = xdg_data_root(xdg, home, false) else { return };
    let Ok(app_dir) = dunce::canonicalize(base.join("CodeNomad")) else { return };
    if app_dir.join("server").exists() || !app_dir.join("bin").join(SERVER_BIN_NAME).exists() {
        return;
    }
    let Some(mut keep_exes) = read_unit_protected_exes(unit_file) else { return };
    if let Some(active) = active_exe {
        keep_exes.extend(canonical_path_variants(active));
    }
    cleanup_legacy_bin_in(&app_dir, &keep_exes, &default_path_in_use);
}

/// True only when `exe` lives inside a canonical, absolute, non-root `APPDIR` or under a known
/// AppImage temporary mount/extraction prefix. An inherited `APPIMAGE` variable does not count.
pub(super) fn is_appimage_exe(exe: &Path, appdir_env: Option<&OsStr>) -> bool {
    let canonical_exe = dunce::canonicalize(exe).unwrap_or_else(|_| exe.to_path_buf());
    if let Some(appdir) = abs_env_path(appdir_env)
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
    let Ok(versions_dir) = dunce::canonicalize(base.join("CodeNomad").join("server").join("versions")) else {
        return false;
    };
    let canonical_exe = dunce::canonicalize(exe).unwrap_or_else(|_| exe.to_path_buf());
    canonical_exe.file_name() == Some(OsStr::new(SERVER_BIN_NAME))
        && canonical_exe.parent().and_then(Path::parent) == Some(versions_dir.as_path())
}

/// True when `target` is a per-user AppImage copy and the running `exe` may take its entry over:
/// an AppImage, another such copy, or a package install (under `/usr` or `/opt`).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn replaces_per_user_copy(
    target: &Path,
    exe: &Path,
    appdir: Option<&OsStr>,
    xdg_data_home: Option<&OsStr>,
    home: Option<&OsStr>,
) -> bool {
    is_per_user_appimage_copy(target, xdg_data_home, home)
        && (is_appimage_exe(exe, appdir)
            || is_per_user_appimage_copy(exe, xdg_data_home, home)
            || exe.starts_with("/usr")
            || exe.starts_with("/opt"))
}

/// True when `target` is a per-user server copy staged from an AppImage (either under
/// `CodeNomad/server/versions/<key>/codenomad-rs` or the legacy `CodeNomad/bin/codenomad-rs`).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn is_per_user_appimage_copy(target: &Path, xdg_data_home: Option<&OsStr>, home: Option<&OsStr>) -> bool {
    if is_staged_exe(target, xdg_data_home, home) {
        return true;
    }
    let Ok(base) = xdg_data_root(xdg_data_home, home, false) else { return false };
    let Ok(app_dir) = dunce::canonicalize(base.join("CodeNomad")) else { return false };
    let legacy_bin = app_dir.join("bin").join(SERVER_BIN_NAME);
    let canonical_target = dunce::canonicalize(target).unwrap_or_else(|_| target.to_path_buf());
    canonical_target == legacy_bin || dunce::canonicalize(&legacy_bin).is_ok_and(|c| c == canonical_target)
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn needs_stage_lock(exe: &Path, appdir: Option<&OsStr>, xdg: Option<&OsStr>, home: Option<&OsStr>) -> bool {
    is_appimage_exe(exe, appdir)
        || is_staged_exe(exe, xdg, home)
        || xdg_data_root(xdg, home, false).is_ok_and(|b| b.join("CodeNomad").join("server").is_dir())
}

fn abs_env_path(value: Option<&OsStr>) -> Option<PathBuf> {
    value.filter(|v| !v.is_empty()).map(PathBuf::from).filter(|p| p.is_absolute())
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn default_systemd_unit_file(home: Option<&OsStr>, unit_name: &str) -> Option<PathBuf> {
    Some(abs_env_path(home)?.join(".config").join("systemd").join("user").join(unit_name))
}

fn is_plain_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| !m.file_type().is_symlink() && m.is_dir())
}

fn is_plain_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| !m.file_type().is_symlink() && m.is_file())
}

fn xdg_data_root(xdg_data_home: Option<&OsStr>, home: Option<&OsStr>, create: bool) -> io::Result<PathBuf> {
    let raw = abs_env_path(xdg_data_home)
        .or_else(|| abs_env_path(home).map(|h| h.join(".local").join("share")))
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

fn ensure_container_dir(path: &Path, enforce_private: bool) -> io::Result<PathBuf> {
    if fs::symlink_metadata(path).is_err() {
        if enforce_private {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            create_private_dir(path)?;
        } else {
            fs::create_dir_all(path)?;
        }
    }
    let canonical = dunce::canonicalize(path)?;
    if !canonical.is_dir() {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("Not a directory: {}", path.display())));
    }
    Ok(canonical)
}

fn create_private_dir(path: &Path) -> io::Result<()> {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    match builder.create(path) {
        Ok(()) => Ok(set_mode(path, 0o700)),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists && is_plain_dir(path) => Ok(()),
        Err(e) => Err(e),
    }
}

fn is_unsupported_lock_error(err: &io::Error) -> bool {
    #[cfg(unix)]
    if matches!(err.raw_os_error(), Some(c) if [libc::ENOTSUP, libc::EOPNOTSUPP, libc::ENOLCK, libc::EINVAL, libc::ENOSYS].contains(&c))
    {
        return true;
    }
    matches!(err.kind(), io::ErrorKind::Unsupported | io::ErrorKind::InvalidInput)
}

fn lock_with_timeout(timeout: Duration, mut try_lock: impl FnMut() -> Result<(), TryLockError>) -> io::Result<bool> {
    let deadline = Instant::now() + timeout;
    loop {
        match try_lock() {
            Ok(()) => return Ok(true),
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => thread::sleep(LOCK_POLL_INTERVAL),
            Err(TryLockError::WouldBlock) => {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "Timed out waiting for AppImage staging lock"));
            }
            Err(TryLockError::Error(err)) if is_unsupported_lock_error(&err) => {
                LOGGED_LOCK_UNSUPPORTED.call_once(|| {
                    eprintln!("[login-start] staging file lock unsupported ({err}); skipping old version cleanup");
                });
                return Ok(false);
            }
            Err(TryLockError::Error(err)) => return Err(err),
        }
    }
}

fn acquire_stage_lock(server_dir: &Path, timeout: Duration) -> io::Result<Option<File>> {
    let lock_path = server_dir.join(STAGE_LOCK);
    if fs::symlink_metadata(&lock_path).is_ok_and(|m| m.file_type().is_symlink() || !m.is_file()) {
        return Err(io::Error::other("Refusing symlink or non-file staging lock"));
    }
    let file = open_nofollow(&lock_path, true, true, false, 0o600)?;
    Ok(lock_with_timeout(timeout, || file.try_lock())?.then_some(file))
}

fn is_complete_staged_payload(dir: &Path, expected_fingerprint: &str) -> bool {
    let marker = dir.join(COMPLETE_MARKER);
    fs::symlink_metadata(&marker).is_ok_and(|m| !m.file_type().is_symlink() && m.is_file() && m.len() <= 256)
        && fs::read_to_string(&marker).ok().is_some_and(|t| t.trim() == expected_fingerprint)
        && PayloadManifest::inspect(&dir.join(SERVER_BIN_NAME))
            .ok()
            .is_some_and(|staged| staged.fingerprint == expected_fingerprint)
}

fn is_unsupported_sync_error(err: &io::Error, is_dir: bool) -> bool {
    #[cfg(unix)]
    if let Some(code) = err.raw_os_error()
        && ([libc::EINVAL, libc::ENOTSUP, libc::EOPNOTSUPP, libc::ENOSYS].contains(&code)
            || (is_dir && [libc::EBADF, libc::EROFS].contains(&code)))
    {
        return true;
    }
    #[cfg(not(unix))]
    let _ = is_dir;
    matches!(err.kind(), io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported)
}

fn sync_file_with(op: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    match op() {
        Ok(()) => Ok(()),
        Err(err) if is_unsupported_sync_error(&err, false) => Ok(()),
        Err(err) => Err(err),
    }
}

fn sync_file(file: &File) -> io::Result<()> {
    sync_file_with(|| file.sync_all())
}

#[cfg_attr(not(unix), allow(dead_code))]
fn sync_dir_with(op: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    match op() {
        Ok(()) => Ok(()),
        Err(err) if is_unsupported_sync_error(&err, true) => Ok(()),
        Err(err) => Err(err),
    }
}

fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    return sync_dir_with(|| File::open(dir).and_then(|f| f.sync_all()));
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}

fn copy_file_synced(src: &Path, dst: &Path, mode: u32) -> io::Result<()> {
    let mut reader = open_nofollow(src, false, false, false, 0)?;
    let mut writer = open_nofollow(dst, true, false, true, mode)?;
    io::copy(&mut reader, &mut writer)?;
    sync_file(&writer)?;
    set_mode(dst, mode);
    Ok(())
}

fn copy_tree_synced(src_root: &Path, dst_root: &Path, files: &[PathBuf]) -> io::Result<()> {
    create_private_dir(dst_root)?;
    let mut dirs = vec![dst_root.to_path_buf()];
    for rel in files {
        let mut cursor = dst_root.to_path_buf();
        for component in rel.parent().into_iter().flat_map(Path::components) {
            cursor.push(component.as_os_str());
            if !cursor.exists() {
                create_private_dir(&cursor)?;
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
    create_private_dir(tmp_dir)?;
    copy_file_synced(&payload.exe, &tmp_dir.join(SERVER_BIN_NAME), 0o700)?;
    copy_tree_synced(&payload.public_dir, &tmp_dir.join("public"), &payload.public_files)?;
    copy_tree_synced(&payload.plugins_dir, &tmp_dir.join("plugins"), &payload.plugins_files)?;
    let marker = tmp_dir.join(COMPLETE_MARKER);
    let mut file = open_nofollow(&marker, true, false, true, 0o600)?;
    file.write_all(format!("{}\n", payload.fingerprint).as_bytes())?;
    sync_file(&file)?;
    set_mode(&marker, 0o600);
    sync_dir(tmp_dir)
}

fn remove_stale_temp_entries(versions_dir: &Path, is_in_use: &impl Fn(&Path) -> bool) {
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
            && !is_in_use(&path)
        {
            let _ = if meta.is_dir() { fs::remove_dir_all(&path) } else { fs::remove_file(&path) };
        }
    }
}

fn publish_staged_dir(
    tmp_dir: &Path,
    target_dir: &Path,
    versions_dir: &Path,
    fingerprint: &str,
    replace_existing: Option<bool>,
    is_in_use: &impl Fn(&Path) -> bool,
) -> io::Result<()> {
    let result = match replace_existing {
        None => fs::rename(tmp_dir, target_dir),
        Some(is_dir) => {
            if is_dir && is_in_use(target_dir) {
                Err(io::Error::other("Incomplete staged version is currently in use"))
            } else {
                let broken = versions_dir.join(format!("{BROKEN_DIR_PREFIX}{}", uuid::Uuid::new_v4()));
                fs::rename(target_dir, &broken).and_then(|()| match fs::rename(tmp_dir, target_dir) {
                    Ok(()) => {
                        if !is_dir {
                            let _ = fs::remove_file(&broken).or_else(|_| fs::remove_dir(&broken));
                        } else if !is_in_use(&broken) {
                            let _ = fs::remove_dir_all(&broken);
                        }
                        Ok(())
                    }
                    Err(err) => {
                        let _ = fs::rename(&broken, target_dir);
                        Err(err)
                    }
                })
            }
        }
    };
    if let Err(err) = result {
        let _ = fs::remove_dir_all(tmp_dir);
        if !is_complete_staged_payload(target_dir, fingerprint) {
            return Err(err);
        }
    }
    Ok(())
}

fn stage_payload_locked_with(
    exe: &Path,
    versions_dir: &Path,
    has_lock: bool,
    is_in_use: impl Fn(&Path) -> bool,
) -> io::Result<PathBuf> {
    let payload = PayloadManifest::inspect(exe)?;
    let versions_dir = ensure_container_dir(versions_dir, true)?;
    if has_lock {
        remove_stale_temp_entries(&versions_dir, &is_in_use);
    }

    let target_dir = versions_dir.join(&payload.version_key);
    let replace_existing = match fs::symlink_metadata(&target_dir) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => Some(false),
        Ok(_) if is_complete_staged_payload(&target_dir, &payload.fingerprint) => {
            set_mode(&target_dir, 0o700);
            let staged_bin = target_dir.join(SERVER_BIN_NAME);
            set_mode(&staged_bin, 0o700);
            return Ok(staged_bin);
        }
        Ok(_) if is_in_use(&target_dir) => {
            return Err(io::Error::other("Incomplete staged version is currently in use"));
        }
        Ok(_) => Some(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };

    let tmp_dir = versions_dir.join(format!("{TEMP_DIR_PREFIX}{}", uuid::Uuid::new_v4()));
    if let Err(err) = populate_temp_dir(&tmp_dir, &payload) {
        let _ = fs::remove_dir_all(&tmp_dir);
        return Err(err);
    }
    publish_staged_dir(&tmp_dir, &target_dir, &versions_dir, &payload.fingerprint, replace_existing, &is_in_use)?;

    let _ = sync_dir(&versions_dir);
    Ok(target_dir.join(SERVER_BIN_NAME))
}

fn is_systemd_abs_path(raw: &str) -> bool {
    Path::new(raw).is_absolute() || (cfg!(windows) && raw.starts_with('/'))
}

fn parse_systemd_exec_start(value: &str) -> Option<PathBuf> {
    let trimmed = value.trim_start();
    let (quoted, rest) = trimmed.strip_prefix('"').map_or((false, trimmed), |r| (true, r));
    let (mut out, mut chars, mut closed) = (String::with_capacity(rest.len()), rest.chars(), !quoted);
    while let Some(ch) = chars.next() {
        match ch {
            '"' if quoted => {
                closed = true;
                break;
            }
            c if !quoted && c.is_whitespace() => break,
            '\\' if quoted => out.push(chars.next()?),
            '%' if chars.next() == Some('%') => out.push('%'),
            '$' if chars.next() == Some('$') => out.push('$'),
            '%' | '$' => return None,
            other => out.push(other),
        }
    }
    (closed && is_systemd_abs_path(&out)).then(|| PathBuf::from(out))
}

fn parse_systemd_condition_path(value: &str) -> Option<PathBuf> {
    let (mut out, mut chars) = (String::with_capacity(value.len()), value.chars());
    while let Some(ch) = chars.next() {
        match ch {
            '%' if chars.next() == Some('%') => out.push('%'),
            '%' => return None,
            other => out.push(other),
        }
    }
    is_systemd_abs_path(&out).then(|| PathBuf::from(out))
}

pub(super) fn parse_owned_unit_exe(text: &str) -> Option<PathBuf> {
    if !text.contains(SERVER_UNIT_DESCRIPTION) {
        return None;
    }
    let (mut exec_path, mut cond_path) = (None, None);
    for line in text.lines() {
        if let Some(val) = line.strip_prefix("ExecStart=") {
            if exec_path.replace(parse_systemd_exec_start(val)?).is_some() {
                return None;
            }
        } else if let Some(val) = line.strip_prefix("ConditionPathExists=")
            && cond_path.replace(parse_systemd_condition_path(val)?).is_some()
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
    let Ok(app_dir) = dunce::canonicalize(base.join("CodeNomad")) else {
        return Ok(());
    };
    if !app_dir.is_dir() {
        return Ok(());
    }

    if let Ok(versions_dir) = dunce::canonicalize(app_dir.join("server").join("versions"))
        && versions_dir.is_dir()
    {
        remove_stale_temp_entries(&versions_dir, &is_in_use);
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

    cleanup_legacy_bin_in(&app_dir, &keep_exes, &is_in_use);
    Ok(())
}

fn cleanup_legacy_bin_in(app_dir: &Path, keep_exes: &[PathBuf], is_in_use: &impl Fn(&Path) -> bool) {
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
