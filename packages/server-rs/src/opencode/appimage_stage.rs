//! Versioned, atomic staging of the Linux AppImage server payload (`codenomad-rs`, `public/`,
//! `plugins/`) into `<XDG_DATA_HOME or ~/.local/share>/CodeNomad/server/versions/<key>/` so the
//! login-start systemd unit keeps a stable, complete server payload independent of AppImage
//! mounts, moves, or updates.

use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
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
const COPY_BUF_LEN: usize = 64 * 1024;

pub(super) fn is_appimage_exe(exe: &Path, appimage_env: Option<&OsStr>, appdir_env: Option<&OsStr>) -> bool {
    if appimage_env.is_some_and(|v| !v.is_empty()) {
        return true;
    }
    if let Some(dir) = appdir_env.filter(|v| !v.is_empty())
        && exe.starts_with(Path::new(dir))
    {
        return true;
    }
    let lossy = exe.to_string_lossy();
    lossy.starts_with("/tmp/.mount_") || lossy.starts_with("/tmp/appimage_extracted_")
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn is_staged_exe(exe: &Path, xdg_data_home: Option<&OsStr>, home: Option<&OsStr>) -> bool {
    let Ok(base) = xdg_data_root(xdg_data_home, home) else {
        return false;
    };
    let versions_dir = base.join("CodeNomad").join("server").join("versions");
    exe.file_name() == Some(OsStr::new(SERVER_BIN_NAME))
        && exe.parent().and_then(Path::parent) == Some(versions_dir.as_path())
}

pub(super) fn stage_linux_appimage_payload(
    exe: &Path,
    xdg_data_home: Option<&OsStr>,
    home: Option<&OsStr>,
) -> io::Result<PathBuf> {
    stage_payload_with(exe, xdg_data_home, home, default_path_in_use)
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn cleanup_unused(
    active_exe: Option<&Path>,
    xdg_data_home: Option<&OsStr>,
    home: Option<&OsStr>,
) -> io::Result<()> {
    cleanup_unused_with(active_exe, xdg_data_home, home, default_path_in_use)
}

fn xdg_data_root(xdg_data_home: Option<&OsStr>, home: Option<&OsStr>) -> io::Result<PathBuf> {
    if let Some(dir) = xdg_data_home.filter(|v| !v.is_empty()).map(PathBuf::from).filter(|p| p.is_absolute()) {
        return Ok(dir);
    }
    let home = home
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "XDG data directory unavailable"))?;
    Ok(home.join(".local").join("share"))
}

struct SourcePayload {
    exe: PathBuf,
    public_dir: PathBuf,
    plugins_dir: PathBuf,
    public_files: Vec<PathBuf>,
    plugins_files: Vec<PathBuf>,
    fingerprint: String,
    version_key: String,
}

impl SourcePayload {
    fn inspect(exe: &Path) -> io::Result<Self> {
        let exe_meta = fs::symlink_metadata(exe)?;
        if exe_meta.file_type().is_symlink() || !exe_meta.is_file() {
            return Err(io::Error::other("AppImage server executable is not a regular file"));
        }
        let exe_dir = exe.parent().ok_or_else(|| io::Error::other("AppImage server executable has no parent"))?;
        let public_dir = exe_dir.join("public");
        let plugins_dir = exe_dir.join("plugins");

        require_plain_dir(&public_dir, "public")?;
        require_plain_file(&public_dir.join("index.html"), "public/index.html")?;
        require_plain_dir(&plugins_dir, "plugins")?;
        require_plain_file(&plugins_dir.join("codenomad").join("plugin.mjs"), "plugins/codenomad/plugin.mjs")?;

        let mut public_files = Vec::new();
        collect_tree(&public_dir, Path::new(""), &mut public_files)?;
        let mut plugins_files = Vec::new();
        collect_tree(&plugins_dir, Path::new(""), &mut plugins_files)?;

        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; COPY_BUF_LEN];
        hash_file(&mut hasher, &mut buf, SERVER_BIN_NAME, exe)?;
        for rel in &plugins_files {
            let label = format!("plugins/{}", posix_rel(rel));
            hash_file(&mut hasher, &mut buf, &label, &plugins_dir.join(rel))?;
        }
        for rel in &public_files {
            let label = format!("public/{}", posix_rel(rel));
            hash_file(&mut hasher, &mut buf, &label, &public_dir.join(rel))?;
        }
        let digest = hasher.finalize();
        let fingerprint = hex_lower(&digest);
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

fn require_plain_dir(path: &Path, label: &str) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(io::Error::other(format!("AppImage {label} is not a regular directory")));
    }
    Ok(())
}

fn require_plain_file(path: &Path, label: &str) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(io::Error::other(format!("AppImage {label} is missing or not a regular file")));
    }
    Ok(())
}

fn collect_tree(root: &Path, rel: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    let current = if rel.as_os_str().is_empty() { root.to_path_buf() } else { root.join(rel) };
    let mut entries: Vec<_> = fs::read_dir(&current)?.collect::<io::Result<Vec<_>>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name();
        let child_rel = if rel.as_os_str().is_empty() { PathBuf::from(&name) } else { rel.join(&name) };
        let child_path = current.join(&name);
        let meta = fs::symlink_metadata(&child_path)?;
        if meta.file_type().is_symlink() {
            return Err(io::Error::other(format!("Refusing symlink in AppImage payload: {}", child_rel.display())));
        }
        if meta.is_dir() {
            collect_tree(root, &child_rel, out)?;
        } else if meta.is_file() {
            out.push(child_rel);
        } else {
            return Err(io::Error::other(format!(
                "Refusing special file in AppImage payload: {}",
                child_rel.display()
            )));
        }
    }
    Ok(())
}

fn posix_rel(rel: &Path) -> String {
    rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/")
}

fn hash_file(hasher: &mut Sha256, buf: &mut [u8], label: &str, path: &Path) -> io::Result<()> {
    let mut file = open_regular_read(path)?;
    hasher.update(b"F\0");
    hasher.update(label.as_bytes());
    hasher.update(b"\0");
    let mut total: u64 = 0;
    loop {
        let n = file.read(buf)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        hasher.update(&buf[..n]);
    }
    hasher.update(b"\0");
    hasher.update(total.to_le_bytes());
    Ok(())
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn open_regular_read(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other(format!("Not a regular file: {}", path.display())));
    }
    Ok(file)
}

fn create_private_dir(path: &Path) -> io::Result<()> {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    set_mode(path, 0o700);
    Ok(())
}

fn ensure_dir(path: &Path, enforce_private: bool) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(io::Error::other(format!("Refusing symlink or non-directory: {}", path.display())));
            }
            if enforce_private {
                set_mode(path, 0o700);
            }
            Ok(())
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => match create_private_dir(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                let meta = fs::symlink_metadata(path)?;
                if meta.file_type().is_symlink() || !meta.is_dir() {
                    return Err(io::Error::other(format!("Refusing symlink or non-directory: {}", path.display())));
                }
                if enforce_private {
                    set_mode(path, 0o700);
                }
                Ok(())
            }
            Err(e) => Err(e),
        },
        Err(e) => Err(e),
    }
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

fn acquire_stage_lock(server_dir: &Path) -> io::Result<File> {
    let lock_path = server_dir.join(STAGE_LOCK);
    if let Ok(meta) = fs::symlink_metadata(&lock_path)
        && (meta.file_type().is_symlink() || !meta.is_file())
    {
        return Err(io::Error::other("Refusing symlink or non-file staging lock"));
    }
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(&lock_path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("Staging lock is not a regular file"));
    }
    file.lock()?;
    Ok(file)
}

fn has_symlink_direct_child(dir: &Path) -> bool {
    for name in [SERVER_BIN_NAME, "public", "plugins", COMPLETE_MARKER] {
        if let Ok(meta) = fs::symlink_metadata(dir.join(name))
            && meta.file_type().is_symlink()
        {
            return true;
        }
    }
    false
}

fn is_complete_payload(dir: &Path, expected_fingerprint: &str) -> bool {
    let is_plain_file = |p: &Path| fs::symlink_metadata(p).is_ok_and(|m| m.is_file() && !m.file_type().is_symlink());
    let is_plain_dir = |p: &Path| fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink());
    if !is_plain_dir(dir)
        || !is_plain_file(&dir.join(SERVER_BIN_NAME))
        || !is_plain_dir(&dir.join("public"))
        || !is_plain_file(&dir.join("public").join("index.html"))
        || !is_plain_dir(&dir.join("plugins"))
        || !is_plain_file(&dir.join("plugins").join("codenomad").join("plugin.mjs"))
    {
        return false;
    }
    let marker_path = dir.join(COMPLETE_MARKER);
    let Ok(meta) = fs::symlink_metadata(&marker_path) else {
        return false;
    };
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > 256 {
        return false;
    }
    fs::read_to_string(&marker_path).ok().is_some_and(|text| text.trim() == expected_fingerprint)
}

fn copy_file_private(src: &Path, dst: &Path, mode: u32, buf: &mut [u8], sync: bool) -> io::Result<()> {
    let mut reader = open_regular_read(src)?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(mode).custom_flags(libc::O_NOFOLLOW);
    }
    let mut writer = options.open(dst)?;
    loop {
        let n = reader.read(buf)?;
        if n == 0 {
            break;
        }
        writer.write_all(&buf[..n])?;
    }
    if sync {
        writer.sync_all()?;
    }
    set_mode(dst, mode);
    Ok(())
}

fn write_marker(path: &Path, fingerprint: &str) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(path)?;
    file.write_all(format!("{fingerprint}\n").as_bytes())?;
    file.sync_all()?;
    set_mode(path, 0o600);
    Ok(())
}

fn ensure_nested_private_dirs(base: &Path, rel_parent: &Path) -> io::Result<()> {
    let mut cursor = base.to_path_buf();
    for component in rel_parent.components() {
        cursor.push(component.as_os_str());
        ensure_dir(&cursor, true)?;
    }
    Ok(())
}

fn populate_temp_dir(tmp_dir: &Path, payload: &SourcePayload) -> io::Result<()> {
    create_private_dir(tmp_dir)?;
    let mut buf = vec![0u8; COPY_BUF_LEN];

    copy_file_private(&payload.exe, &tmp_dir.join(SERVER_BIN_NAME), 0o700, &mut buf, true)?;

    let public_dst = tmp_dir.join("public");
    create_private_dir(&public_dst)?;
    for rel in &payload.public_files {
        if let Some(parent) = rel.parent()
            && !parent.as_os_str().is_empty()
        {
            ensure_nested_private_dirs(&public_dst, parent)?;
        }
        copy_file_private(&payload.public_dir.join(rel), &public_dst.join(rel), 0o600, &mut buf, false)?;
    }

    let plugins_dst = tmp_dir.join("plugins");
    create_private_dir(&plugins_dst)?;
    for rel in &payload.plugins_files {
        if let Some(parent) = rel.parent()
            && !parent.as_os_str().is_empty()
        {
            ensure_nested_private_dirs(&plugins_dst, parent)?;
        }
        copy_file_private(&payload.plugins_dir.join(rel), &plugins_dst.join(rel), 0o600, &mut buf, false)?;
    }

    write_marker(&tmp_dir.join(COMPLETE_MARKER), &payload.fingerprint)?;
    Ok(())
}

fn sync_dir_best_effort(dir: &Path) {
    #[cfg(unix)]
    if let Ok(file) = File::open(dir) {
        let _ = file.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

fn stage_payload_with(
    exe: &Path,
    xdg_data_home: Option<&OsStr>,
    home: Option<&OsStr>,
    is_in_use: impl Fn(&Path) -> bool,
) -> io::Result<PathBuf> {
    let payload = SourcePayload::inspect(exe)?;
    let base = xdg_data_root(xdg_data_home, home)?;
    fs::create_dir_all(&base)?;

    let app_dir = base.join("CodeNomad");
    ensure_dir(&app_dir, false)?;
    let server_dir = app_dir.join("server");
    ensure_dir(&server_dir, true)?;
    let versions_dir = server_dir.join("versions");
    ensure_dir(&versions_dir, true)?;

    let _lock = acquire_stage_lock(&server_dir)?;
    let target_dir = versions_dir.join(&payload.version_key);
    let mut replace_incomplete = false;

    match fs::symlink_metadata(&target_dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() || has_symlink_direct_child(&target_dir) {
                return Err(io::Error::other("Refusing symlink or invalid staged version target"));
            }
            if is_complete_payload(&target_dir, &payload.fingerprint) {
                set_mode(&target_dir, 0o700);
                let staged_bin = target_dir.join(SERVER_BIN_NAME);
                set_mode(&staged_bin, 0o700);
                return Ok(staged_bin);
            }
            if is_in_use(&target_dir) {
                return Err(io::Error::other("Incomplete staged version is currently in use"));
            }
            replace_incomplete = true;
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }

    let tmp_dir = versions_dir.join(format!("{TEMP_DIR_PREFIX}{}", uuid::Uuid::new_v4()));
    if let Err(err) = populate_temp_dir(&tmp_dir, &payload) {
        let _ = fs::remove_dir_all(&tmp_dir);
        return Err(err);
    }

    if replace_incomplete {
        let broken_dir = versions_dir.join(format!("{BROKEN_DIR_PREFIX}{}", uuid::Uuid::new_v4()));
        if let Err(err) = fs::rename(&target_dir, &broken_dir) {
            let _ = fs::remove_dir_all(&tmp_dir);
            return Err(err);
        }
        if let Err(err) = fs::rename(&tmp_dir, &target_dir) {
            let _ = fs::rename(&broken_dir, &target_dir);
            let _ = fs::remove_dir_all(&tmp_dir);
            return Err(err);
        }
        let _ = fs::remove_dir_all(&broken_dir);
    } else if let Err(err) = fs::rename(&tmp_dir, &target_dir) {
        let _ = fs::remove_dir_all(&tmp_dir);
        return Err(err);
    }

    sync_dir_best_effort(&versions_dir);
    Ok(target_dir.join(SERVER_BIN_NAME))
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn cleanup_unused_with(
    active_exe: Option<&Path>,
    xdg_data_home: Option<&OsStr>,
    home: Option<&OsStr>,
    is_in_use: impl Fn(&Path) -> bool,
) -> io::Result<()> {
    let base = xdg_data_root(xdg_data_home, home)?;
    let app_dir = base.join("CodeNomad");
    let Ok(app_meta) = fs::symlink_metadata(&app_dir) else {
        return Ok(());
    };
    if app_meta.file_type().is_symlink() || !app_meta.is_dir() {
        return Ok(());
    }

    let server_dir = app_dir.join("server");
    if let Ok(server_meta) = fs::symlink_metadata(&server_dir)
        && !server_meta.file_type().is_symlink()
        && server_meta.is_dir()
    {
        let _lock = acquire_stage_lock(&server_dir)?;
        let versions_dir = server_dir.join("versions");
        let active_version_dir = active_exe.and_then(Path::parent);
        if let Ok(v_meta) = fs::symlink_metadata(&versions_dir)
            && !v_meta.file_type().is_symlink()
            && v_meta.is_dir()
        {
            for entry in fs::read_dir(&versions_dir)?.flatten() {
                let path = entry.path();
                let Ok(meta) = fs::symlink_metadata(&path) else {
                    continue;
                };
                if meta.file_type().is_symlink() {
                    continue;
                }
                let name = entry.file_name();
                let name = name.to_string_lossy();
                let is_temp = name.starts_with(TEMP_DIR_PREFIX) || name.starts_with(BROKEN_DIR_PREFIX);
                let is_version = name.starts_with(VERSION_DIR_PREFIX);
                if !is_temp && !is_version {
                    continue;
                }
                if active_version_dir == Some(path.as_path()) {
                    continue;
                }
                if is_version && is_in_use(&path) {
                    continue;
                }
                if meta.is_dir() {
                    let _ = fs::remove_dir_all(&path);
                } else {
                    let _ = fs::remove_file(&path);
                }
            }
        }
    }

    cleanup_legacy_bin(&app_dir, active_exe, &is_in_use);
    Ok(())
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn cleanup_legacy_bin(app_dir: &Path, active_exe: Option<&Path>, is_in_use: &impl Fn(&Path) -> bool) {
    let legacy_dir = app_dir.join("bin");
    let Ok(dir_meta) = fs::symlink_metadata(&legacy_dir) else {
        return;
    };
    if dir_meta.file_type().is_symlink() || !dir_meta.is_dir() {
        return;
    }
    let legacy_bin = legacy_dir.join(SERVER_BIN_NAME);
    if active_exe == Some(legacy_bin.as_path()) {
        return;
    }
    let Ok(bin_meta) = fs::symlink_metadata(&legacy_bin) else {
        return;
    };
    if bin_meta.file_type().is_symlink() || !bin_meta.is_file() || is_in_use(&legacy_bin) {
        return;
    }
    if fs::remove_file(&legacy_bin).is_ok() {
        let _ = fs::remove_dir(&legacy_dir);
    }
}

#[cfg(target_os = "linux")]
fn default_path_in_use(target: &Path) -> bool {
    let Ok(entries) = fs::read_dir("/proc") else {
        // Fail closed: if /proc cannot be inspected, assume in use rather than deleting live files.
        return true;
    };
    let target_str = target.to_string_lossy();
    let deleted_exact = format!("{target_str} (deleted)");
    let deleted_prefix = format!("{target_str}/");
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !name.to_string_lossy().bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(link) = fs::read_link(entry.path().join("exe")) else {
            continue;
        };
        let link_str = link.to_string_lossy();
        if link == target
            || link.starts_with(target)
            || link_str == deleted_exact
            || link_str.starts_with(&deleted_prefix)
        {
            return true;
        }
    }
    false
}

#[cfg(not(target_os = "linux"))]
fn default_path_in_use(_target: &Path) -> bool {
    false
}
