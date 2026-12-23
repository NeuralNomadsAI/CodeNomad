//! The native CodeNomad desktop application's per-user Windows install, shared by its setup and
//! by the application, which removes itself and refreshes its entry after an update.
//!
//! ```text
//! %LOCALAPPDATA%\Programs\<name>\                      the install root, replaced whole by an update
//!   codenomad-rune.exe
//! Start menu\Programs\<name>.lnk                       carries the AppUserModelID, so a pin, the
//! Desktop\<name>.lnk (optional)                        window and the toasts share one identity
//! HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\<id>    Apps & features
//! ```
//!
//! Every file is under the user's profile and every key under `HKEY_CURRENT_USER`, so nothing
//! needs an administrator. A copy is the install when the entry names its folder
//! ([`installed_root`]); any other copy (a build folder, an unpacked archive) registers nothing.
//!
//! Derived from `crates/win-install` of `anomalyco/opencode-rune` (MIT, see
//! `THIRD_PARTY_NOTICES.md`).
#![cfg(windows)]
#![deny(unsafe_op_in_unsafe_fn)]

use std::path::{Path, PathBuf};
use std::time::Duration;

mod daemon;
mod folders;
mod process;
mod registry;
mod root;
mod shortcut;
#[cfg(test)]
mod tests;
mod uninstall;

pub use process::{attach_parent_console, close_running, running_under};
pub use root::check_install_target;
pub use uninstall::run_if_asked as run_uninstall_if_asked;

/// Returns `"11"` on Windows 11 (build >= 22000) or `"10"` on Windows 10, read safely from
/// `HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\CurrentBuildNumber`.
pub fn windows_major_marketing_version() -> Option<&'static str> {
    let key = windows_registry::LOCAL_MACHINE
        .open(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion")
        .ok()?;
    let build: u32 = key
        .get_string("CurrentBuildNumber")
        .ok()?
        .trim()
        .parse()
        .ok()?;
    if build >= 22_000 {
        Some("11")
    } else if build >= 10_240 {
        Some("10")
    } else {
        None
    }
}

/// The application's executable in the install root.
pub const EXE: &str = "CodeNomad.exe";
/// Executable name used by pre-2.0 CodeNomad Rune installs, recognized during migration.
pub const LEGACY_RUNE_EXE: &str = "codenomad-rune.exe";
/// Executable name used by legacy Tauri 1.x CodeNomad installs, recognized during migration.
pub const LEGACY_TAURI_EXE: &str = "codenomad-tauri.exe";
/// Display and folder name used by pre-2.0 CodeNomad Rune installs.
pub const LEGACY_RUNE_NAME: &str = "CodeNomad Rune";
/// The AppUserModelID the application takes for its window and toasts
/// (`codenomad-windows-notifications`), and the key of its Apps & features entry.
pub const APP_ID: &str = "ai.neuralnomads.codenomad.rune";
/// The publisher Apps & features shows, as for the Tauri application.
pub const PUBLISHER: &str = "neuralnomads";

pub use registry::{LegacyTauriInstall, legacy_tauri_install};

/// What one build installs as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Product {
    /// The Start menu entry, the install folder and the Apps & features name.
    pub name: String,
    /// The AppUserModelID and the key of the Apps & features entry.
    pub id: String,
    pub version: String,
}

impl Product {
    /// What a release installs as: `CodeNomad` in `%LOCALAPPDATA%\Programs\CodeNomad`.
    pub fn release(version: &str) -> Product {
        Product {
            name: "CodeNomad".into(),
            id: APP_ID.into(),
            version: version.into(),
        }
    }
}

/// Whether `root` holds the installed application executable (current or pre-rename Rune).
pub fn has_app_exe(root: &Path) -> bool {
    root.join(EXE).is_file() || root.join(LEGACY_RUNE_EXE).is_file()
}

/// Registered pre-rename `CodeNomad Rune` install root, when present on this user account.
pub fn legacy_rune_root(p: &Product) -> Option<PathBuf> {
    let root = installed_root(p)?;
    let named_rune = root
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case(LEGACY_RUNE_NAME));
    (named_rune || root.join(LEGACY_RUNE_EXE).is_file()).then_some(root)
}

/// Where the setup installs `p` by default: `%LOCALAPPDATA%\Programs\<name>`.
pub fn default_root(p: &Product) -> Option<PathBuf> {
    Some(folders::user_programs()?.join(&p.name))
}

/// The folder `p`'s Apps & features entry names, when it is installed.
pub fn installed_root(p: &Product) -> Option<PathBuf> {
    registry::entry_root(p)
}

/// Registers the install at `root`: the Start menu shortcut (and the desktop one when asked) and
/// the Apps & features entry. A shortcut of the same name that starts another program is never
/// replaced: nothing is written and the error names it ([`check_shortcuts`] says so beforehand).
pub fn register(p: &Product, root: &Path, desktop_shortcut: bool) -> Result<(), String> {
    register_in(p, root, &link_dirs(desktop_shortcut)?)
}

/// Refuses when a shortcut `register` would write already starts another program, so the setup
/// can say so before it replaces any file.
pub fn check_shortcuts(p: &Product, root: &Path, desktop_shortcut: bool) -> Result<(), String> {
    check_links(p, root, &links(p, &link_dirs(desktop_shortcut)?))
}

fn link_dirs(desktop_shortcut: bool) -> Result<Vec<PathBuf>, String> {
    let mut dirs = vec![folders::programs().ok_or("no Start menu folder")?];
    if desktop_shortcut {
        dirs.push(folders::desktop().ok_or("no Desktop folder")?);
    }
    Ok(dirs)
}

fn links(p: &Product, link_dirs: &[PathBuf]) -> Vec<PathBuf> {
    link_dirs.iter().map(|d| d.join(link_name(p))).collect()
}

fn is_legacy_tauri_target(target: &Path, tauri_exe: Option<&Path>) -> bool {
    tauri_exe.is_some_and(|te| same_path(target, te))
        || target
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case(LEGACY_TAURI_EXE))
}

fn check_links(p: &Product, root: &Path, links: &[PathBuf]) -> Result<(), String> {
    let exe = root.join(EXE);
    let legacy_exe = root.join(LEGACY_RUNE_EXE);
    let installed = installed_root(p);
    let tauri_exe = legacy_tauri_install().map(|t| t.exe);
    for link in links.iter().filter(|link| link.exists()) {
        let target = shortcut::target_of(link);
        let ours = target.as_deref().is_some_and(|t| {
            same_path(t, &exe)
                || same_path(t, &legacy_exe)
                || installed.as_deref().is_some_and(|r| {
                    same_path(t, &r.join(EXE)) || same_path(t, &r.join(LEGACY_RUNE_EXE))
                })
                || is_legacy_tauri_target(t, tauri_exe.as_deref())
        });
        if !ours {
            return Err(format!("{} already starts another program", link.display()));
        }
    }
    Ok(())
}

/// Whether the user's Desktop currently holds a shortcut to a legacy CodeNomad Rune or Tauri 1.x
/// install that should be preserved as `CodeNomad.lnk` during silent migration.
pub fn has_legacy_desktop_shortcut(old_root: Option<&Path>) -> bool {
    let Some(desktop) = folders::desktop() else {
        return false;
    };
    if let Some(root) = old_root {
        let link = desktop.join(format!("{LEGACY_RUNE_NAME}.lnk"));
        if shortcut::target_of(&link).is_some_and(|t| {
            same_path(&t, &root.join(LEGACY_RUNE_EXE)) || same_path(&t, &root.join(EXE))
        }) {
            return true;
        }
    }
    let tauri_exe = legacy_tauri_install().map(|t| t.exe);
    let link = desktop.join("CodeNomad.lnk");
    if shortcut::target_of(&link).is_some_and(|t| is_legacy_tauri_target(&t, tauri_exe.as_deref()))
    {
        return true;
    }
    false
}

/// Removes `CodeNomad Rune.lnk` shortcuts pointing at `old_root` from Start menu, Desktop and
/// taskbar pins after a migration to `CodeNomad`.
pub fn remove_legacy_rune_shortcuts(old_root: &Path) -> Vec<String> {
    let dirs: Vec<PathBuf> = [
        folders::programs(),
        folders::desktop(),
        folders::taskbar_pins(),
    ]
    .into_iter()
    .flatten()
    .collect();
    let legacy_exe = old_root.join(LEGACY_RUNE_EXE);
    let current_exe = old_root.join(EXE);
    let mut done = Vec::new();
    for link in dirs
        .iter()
        .map(|dir| dir.join(format!("{LEGACY_RUNE_NAME}.lnk")))
    {
        let ours = shortcut::target_of(&link)
            .is_some_and(|t| same_path(&t, &legacy_exe) || same_path(&t, &current_exe));
        if ours && std::fs::remove_file(&link).is_ok() {
            done.push(format!("removed {}", link.display()));
        }
    }
    done
}

/// Closes any running legacy Tauri 1.x CodeNomad instance and surgically removes only Tauri 1.x's
/// own program files (`codenomad-tauri.exe`, `uninstall.exe`, bundled `resources/`) and its Apps &
/// features entry. Never invokes `uninstall.exe` and never touches CodeNomad 2.0 data directories
/// (`rune/`, `state/`, `opencode-bun/`, `device-speech/`, etc.) that share `%LOCALAPPDATA%\CodeNomad`.
pub fn remove_legacy_tauri(close_grace: Duration, log: &dyn Fn(&str)) {
    let Some(tauri) = legacy_tauri_install() else {
        return;
    };
    log(&format!(
        "found legacy Tauri install at {}",
        tauri.root.display()
    ));
    let _ = process::close_executable(&tauri.exe, close_grace);
    let resources = tauri.root.join("resources");
    let is_tauri_resources = resources.is_dir()
        && !root::is_link(&resources)
        && (resources.join("ui-loading").is_dir() || resources.join("server").is_dir());
    if is_tauri_resources {
        let _ = close_running(&resources, close_grace);
        if remove_dir(&resources) {
            log(&format!("removed legacy Tauri {}", resources.display()));
        }
    }
    for file in [Some(&tauri.exe), tauri.uninstall_exe.as_ref()]
        .into_iter()
        .flatten()
    {
        if file.is_file() && !root::is_link(file) && std::fs::remove_file(file).is_ok() {
            log(&format!("removed legacy Tauri {}", file.display()));
        }
    }
    for dir in [
        folders::programs(),
        folders::desktop(),
        folders::taskbar_pins(),
    ]
    .into_iter()
    .flatten()
    {
        let link = dir.join("CodeNomad.lnk");
        if shortcut::target_of(&link).is_some_and(|t| is_legacy_tauri_target(&t, Some(&tauri.exe)))
            && std::fs::remove_file(&link).is_ok()
        {
            log(&format!("removed legacy Tauri {}", link.display()));
        }
    }
    if let Some(removed) = registry::remove_legacy_tauri_entry() {
        log(&removed);
    }
}

fn register_in(p: &Product, root: &Path, link_dirs: &[PathBuf]) -> Result<(), String> {
    let exe = root.join(EXE);
    if !exe.is_file() {
        return Err(format!("{} has no {EXE}", root.display()));
    }
    let links = links(p, link_dirs);
    check_links(p, root, &links)?;
    let workdir = folders::profile().unwrap_or_else(|| root.to_path_buf());
    register_links(
        &links,
        |link| shortcut::create(link, &exe, &p.id, &p.name, &workdir),
        || registry::write_entry(p, root, size_kb(root)),
    )
}

fn register_links(
    links: &[PathBuf],
    create: impl Fn(&Path) -> Result<(), String>,
    write_entry: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let mut saved = Vec::new();
    let result = (|| {
        for link in links {
            let previous = match std::fs::read(link) {
                Ok(bytes) => Some(bytes),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(format!("{}: {e}", link.display())),
            };
            // A failed IPersistFile::Save can itself leave a partial file.
            saved.push((link, previous));
            create(link)?;
        }
        write_entry()
    })();
    result.map_err(|mut why| {
        for (link, previous) in saved.into_iter().rev() {
            let restored = match previous {
                Some(bytes) => std::fs::write(link, bytes),
                None => std::fs::remove_file(link).or_else(|e| match e.kind() {
                    std::io::ErrorKind::NotFound => Ok(()),
                    _ => Err(e),
                }),
            };
            if let Err(e) = restored {
                why.push_str(&format!("; couldn't restore {}: {e}", link.display()));
            }
        }
        why
    })
}

/// After an update put a new version in `root`: its version and size in Apps & features. Does
/// nothing when `root` is not `p`'s registered install.
pub fn refresh(p: &Product, root: &Path) -> Result<(), String> {
    if !installed_root(p).is_some_and(|r| same_path(&r, root)) {
        return Ok(());
    }
    registry::write_entry(p, root, size_kb(root))
}

/// Takes away what the install at `root` left outside its folder: the shortcuts that start it
/// (a taskbar pin too), its Apps & features entry, and the notification identities the
/// application registered with its toasts. Returns what it changed, for the log.
pub fn unregister(p: &Product, root: &Path) -> Vec<String> {
    let dirs = [
        folders::programs(),
        folders::desktop(),
        folders::taskbar_pins(),
    ];
    let dirs: Vec<PathBuf> = dirs.into_iter().flatten().collect();
    unregister_in(p, root, &dirs)
}

fn unregister_in(p: &Product, root: &Path, link_dirs: &[PathBuf]) -> Vec<String> {
    let mut done = Vec::new();
    let exe = root.join(EXE);
    for link in link_dirs.iter().map(|dir| dir.join(link_name(p))) {
        let ours = shortcut::target_of(&link).is_some_and(|target| same_path(&target, &exe));
        if ours && std::fs::remove_file(&link).is_ok() {
            done.push(format!("removed {}", link.display()));
        }
    }
    if installed_root(p).is_some_and(|r| same_path(&r, root)) {
        done.extend(registry::remove_entry(p));
        done.extend(registry::remove_identities(p));
    }
    done
}

/// Removes `dir` and everything in it, retrying while a scanner or an exiting process still
/// holds a file. True once it is gone.
pub fn remove_dir(dir: &Path) -> bool {
    for _ in 0..40 {
        if std::fs::remove_dir_all(dir).is_ok() || !dir.exists() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    false
}

fn link_name(p: &Product) -> String {
    format!("{}.lnk", p.name)
}

/// Whether `a` and `b` name the same on-disk path: short 8.3 names, `\\?\` prefixes, junctions,
/// case and trailing separators normalized through [`root::real_plain`], falling back to the
/// nearest existing ancestor when a path does not exist yet.
pub fn same_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        crate::root::real_plain(p)
            .trim_end_matches(['\\', '/'])
            .to_lowercase()
    };
    norm(a) == norm(b)
}

/// What the install takes on disk, for Apps & features.
fn size_kb(root: &Path) -> u32 {
    fn walk(dir: &Path) -> u64 {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| match entry.metadata() {
                Ok(m) if m.is_dir() => walk(&entry.path()),
                Ok(m) => m.len(),
                Err(_) => 0,
            })
            .sum()
    }
    u32::try_from(walk(root) / 1024).unwrap_or(u32::MAX)
}
