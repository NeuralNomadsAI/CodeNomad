//! The installing itself, shared by the pages and `--silent`.

use std::fs::OpenOptions;
use std::io::Write as _;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use codenomad_windows_install::{self as windows_install, EXE, Product};

/// The application: a zip of its install folder (see `build.rs`).
static PAYLOAD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/payload.zip"));

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const DETACHED_PROCESS: u32 = 0x0000_0008;
/// How long a running copy has to close on its own before the setup ends it.
const CLOSE_GRACE: Duration = Duration::from_secs(10);

fn product() -> Product {
    let version = option_env!("CODENOMAD_RUNE_VERSION").filter(|v| !v.is_empty());
    Product::release(version.unwrap_or(env!("CARGO_PKG_VERSION")))
}

/// What the command line asked for.
#[derive(Clone, Default)]
pub struct Args {
    pub silent: bool,
    pub desktop_shortcut: bool,
    pub launch: bool,
    pub dir: Option<PathBuf>,
    pub log: Option<PathBuf>,
}

impl Args {
    fn parse() -> Args {
        let mut a = Args::default();
        let mut it = std::env::args().skip(1);
        while let Some(flag) = it.next() {
            match flag.as_str() {
                "--silent" | "/S" => a.silent = true,
                "--desktop-shortcut" => a.desktop_shortcut = true,
                "--launch" => a.launch = true,
                "--dir" => a.dir = it.next().map(PathBuf::from),
                "--log" => a.log = it.next().map(PathBuf::from),
                _ => {}
            }
        }
        a
    }

    pub fn log(&self, line: &str) {
        let Some(path) = &self.log else { return };
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
            writeln!(f, "[setup pid {}] {line}", std::process::id()).ok();
        }
    }
}

pub fn run() -> i32 {
    let args = Args::parse();
    let p = product();
    let Some(requested_root) = folder(args.dir.as_deref(), &p) else {
        args.log("no folder to install in: --dir takes an absolute path");
        return 1;
    };
    let legacy_rune = windows_install::legacy_rune_root(&p);
    // Old CodeNomad Rune auto-updaters pass `--dir <Programs>\CodeNomad Rune`.
    // Redirect that legacy default folder to `<Programs>\CodeNomad` so silent upgrades
    // complete the rename cleanly while keeping explicit custom folders in place.
    let migrating_legacy_folder = legacy_rune.as_deref().is_some_and(|old| {
        windows_install::same_path(&requested_root, old)
            && old
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case(windows_install::LEGACY_RUNE_NAME))
    });
    let root = if migrating_legacy_folder {
        windows_install::default_root(&p).unwrap_or(requested_root)
    } else {
        requested_root
    };
    if !args.silent {
        return crate::pages::run(&p, &root, &args);
    }
    let desktop_shortcut = args.desktop_shortcut
        || windows_install::has_legacy_desktop_shortcut(legacy_rune.as_deref());
    match install(&p, &root, desktop_shortcut, &|line| args.log(line)) {
        Ok(()) if args.launch => launch(&root, &args),
        Ok(()) => 0,
        Err(e) => {
            args.log(&format!("couldn't install: {e}"));
            1
        }
    }
}

/// The folder to install in: `--dir` as Windows spells it (one kind of separator, no `.` or
/// `..`), so the entry written for it compares equal to the folder the application later runs
/// from; else the default. A relative `--dir` is refused: it would depend on where the setup was
/// started.
fn folder(dir: Option<&Path>, p: &Product) -> Option<PathBuf> {
    match dir {
        // A drive or a share only: a `\\?\` or `\\.\` path names the same folders another way,
        // past the checks that compare paths.
        Some(dir) if dir.is_absolute() && plain(dir) => {
            let spelled = std::path::absolute(dir).ok()?;
            Some(spelled.components().collect())
        }
        Some(_) => None,
        None => windows_install::default_root(p),
    }
}

fn plain(dir: &Path) -> bool {
    use std::path::{Component, Prefix};
    matches!(
        dir.components().next(),
        Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::UNC(..))
    )
}

/// What must hold before anything is closed or replaced: the folder is replaced whole, so it
/// must be nothing but this install, and the shortcuts must be free to write.
pub fn preflight(p: &Product, root: &Path, desktop_shortcut: bool) -> Result<(), String> {
    windows_install::check_install_target(p, root).map_err(|why| {
        format!(
            "{} can't be installed in {}: {why}.",
            p.name,
            root.display()
        )
    })?;
    windows_install::check_shortcuts(p, root, desktop_shortcut)
}
/// Whether a copy of the application runs from `root`, which installing closes.
pub fn running(root: &Path) -> bool {
    !windows_install::running_under(root).is_empty()
}

/// Installs the payload at `root` and registers it.
pub fn install(
    p: &Product,
    root: &Path,
    desktop_shortcut: bool,
    log: &dyn Fn(&str),
) -> Result<(), String> {
    install_payload(PAYLOAD, p, root, desktop_shortcut, log)
}

fn install_payload(
    payload: &[u8],
    p: &Product,
    root: &Path,
    desktop_shortcut: bool,
    log: &dyn Fn(&str),
) -> Result<(), String> {
    log(&format!(
        "installing {} {} into {}",
        p.name,
        p.version,
        root.display()
    ));
    let legacy_rune = windows_install::legacy_rune_root(p);
    preflight(p, root, desktop_shortcut)?;
    if !windows_install::close_running(root, CLOSE_GRACE) {
        return Err(format!(
            "{} is still running. Close it and try again.",
            p.name
        ));
    }
    if let Some(old_root) = legacy_rune
        .as_deref()
        .filter(|old| !windows_install::same_path(old, root))
        && !windows_install::close_running(old_root, CLOSE_GRACE)
    {
        return Err(format!(
            "{} is still running. Close it and try again.",
            windows_install::LEGACY_RUNE_NAME
        ));
    }
    windows_install::remove_legacy_tauri(CLOSE_GRACE, log);
    place_and_register(payload, root, log, || {
        windows_install::register(p, root, desktop_shortcut)
    })?;
    log(&format!(
        "registered {} (Start menu{}, Apps & features)",
        p.name,
        if desktop_shortcut { ", desktop" } else { "" }
    ));
    // Clean up legacy `CodeNomad Rune` shortcuts and relocated install folder after registration.
    for removed in windows_install::remove_legacy_rune_shortcuts(root) {
        log(&removed);
    }
    if let Some(old_root) = legacy_rune
        .as_deref()
        .filter(|old| !windows_install::same_path(old, root))
    {
        for removed in windows_install::remove_legacy_rune_shortcuts(old_root) {
            log(&removed);
        }
        if windows_install::remove_dir(old_root) {
            log(&format!(
                "removed legacy install folder {}",
                old_root.display()
            ));
        } else {
            log(&format!(
                "could not remove legacy install folder {}; continuing",
                old_root.display()
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
fn place(payload: &[u8], root: &Path, log: &dyn Fn(&str)) -> Result<(), String> {
    place_and_register(payload, root, log, || Ok(()))
}

/// Keep the previous install beside the new one until registration succeeds.
fn place_and_register(
    payload: &[u8],
    root: &Path,
    log: &dyn Fn(&str),
    register: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    if payload.is_empty() {
        return Err(
            "This setup was built without the application, so there is nothing to install.".into(),
        );
    }
    let parent = root
        .parent()
        .ok_or("The install folder has no parent folder.")?;
    std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    let staging = beside(root, &format!("setup-{}", std::process::id()));
    // PIDs are reused. Only unpack into and clean up a directory we just created.
    std::fs::create_dir(&staging).map_err(|e| format!("{}: {e}", staging.display()))?;
    let result = unpack(payload, &staging).and_then(|app| swap(root, &app, log, register));
    windows_install::remove_dir(&staging);
    result
}

/// Unpacks the payload into `staging` with Windows' own bsdtar; returns the application's folder
/// in it. bsdtar reads its arguments in the ANSI code page, where a user folder named `测试`
/// arrives as `??`: so the zip goes in on standard input and `staging` is the working directory,
/// and no path is an argument.
fn unpack(payload: &[u8], staging: &Path) -> Result<PathBuf, String> {
    let zip = staging.join("payload.zip");
    std::fs::write(&zip, payload).map_err(|e| format!("couldn't write the application: {e}"))?;
    let archive =
        std::fs::File::open(&zip).map_err(|e| format!("couldn't read the application: {e}"))?;
    let system =
        std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    let out = Command::new(system.join("System32").join("tar.exe"))
        .args(["-xf", "-"])
        .current_dir(staging)
        .stdin(archive)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("couldn't run tar: {e}"))?;
    std::fs::remove_file(&zip).ok();
    if !out.status.success() {
        return Err(format!(
            "couldn't unpack the application: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    if staging.join(EXE).is_file() {
        return Ok(staging.to_path_buf());
    }
    let dirs: Vec<PathBuf> = std::fs::read_dir(staging)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    match dirs.as_slice() {
        [one] if one.join(EXE).is_file() => Ok(one.clone()),
        _ => Err(format!("The application in this setup has no {EXE}.")),
    }
}

fn swap(
    root: &Path,
    app: &Path,
    log: &dyn Fn(&str),
    register: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let replacing = root
        .try_exists()
        .map_err(|e| format!("{}: {e}", root.display()))?;
    let old = beside(root, &format!("old-{}", std::process::id()));
    if replacing {
        rename(root, &old)
            .map_err(|e| format!("couldn't move the installed version aside: {e}"))?;
    }
    let result = rename(app, root)
        .map_err(|e| format!("couldn't put the application in {}: {e}", root.display()))
        .and_then(|()| {
            register().map_err(|why| match rename(root, app) {
                Ok(()) => why,
                Err(e) => format!("{why}; couldn't move the new version aside: {e}"),
            })
        });
    if !replacing {
        return result;
    }
    if let Err(why) = result {
        return match rename(&old, root) {
            Ok(()) => Err(why),
            Err(e) => Err(format!(
                "{why}; the installed version is now in {} ({e})",
                old.display()
            )),
        };
    }
    log("replaced the installed version");
    windows_install::remove_dir(&old);
    Ok(())
}

fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut last = None;
    for _ in 0..40 {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) => last = Some(e),
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("rename failed")))
}

/// `<parent>\.<folder>.<what>`, beside the install.
fn beside(root: &Path, what: &str) -> PathBuf {
    let name = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    root.parent()
        .unwrap_or(root)
        .join(format!(".{name}.{what}"))
}

/// Starts the installed application in the user's home folder, as its Start menu shortcut does.
/// The exit code is 0, or 3 when the application is installed but could not be started.
///
/// Without `__COMPAT_LAYER`: Windows starts a setup program with its Program Compatibility
/// Assistant's layer in the environment, and a process created with that variable runs with the
/// shim engine hooking every module, as would every process the application starts afterwards.
pub fn launch(root: &Path, args: &Args) -> i32 {
    let exe = root.join(EXE);
    let home = std::env::var_os("USERPROFILE").map_or_else(|| root.to_path_buf(), PathBuf::from);
    match Command::new(&exe)
        .current_dir(home)
        .env_remove("__COMPAT_LAYER")
        .creation_flags(DETACHED_PROCESS)
        .spawn()
    {
        Ok(child) => {
            args.log(&format!("started {} (pid {})", exe.display(), child.id()));
            0
        }
        Err(e) => {
            args.log(&format!("couldn't start {}: {e}", exe.display()));
            3
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scratch folder, and a zip of an install folder holding `files`.
    fn scratch(tag: &str, files: &[(&str, &str)]) -> (PathBuf, Vec<u8>) {
        let dir =
            std::env::temp_dir().join(format!("codenomad-rune-setup-{}-{tag}", std::process::id()));
        windows_install::remove_dir(&dir);
        let source = dir.join("source");
        std::fs::create_dir_all(&source).unwrap();
        for (name, text) in files {
            std::fs::write(source.join(name), text).unwrap();
        }
        let zipped = Command::new("tar.exe")
            .args(["-a", "-cf", "../payload.zip", "*"])
            .current_dir(&source)
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .unwrap();
        assert!(zipped.success());
        let payload = std::fs::read(dir.join("payload.zip")).unwrap();
        (dir, payload)
    }

    fn left_beside(root: &Path) -> Vec<String> {
        std::fs::read_dir(root.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with('.'))
            .collect()
    }

    #[test]
    fn place_installs_then_replaces_the_previous_version_and_leaves_nothing_beside() {
        let (dir, first) = scratch("replace", &[(EXE, "one"), ("old-only.txt", "x")]);
        let root = dir.join("测试 app");
        place(&first, &root, &|_| {}).unwrap();
        assert_eq!(std::fs::read_to_string(root.join(EXE)).unwrap(), "one");

        let (other, second) = scratch("replace-2", &[(EXE, "two")]);
        place(&second, &root, &|_| {}).unwrap();

        assert_eq!(std::fs::read_to_string(root.join(EXE)).unwrap(), "two");
        assert!(!root.join("old-only.txt").exists());
        assert_eq!(left_beside(&root), Vec::<String>::new());
        windows_install::remove_dir(&dir);
        windows_install::remove_dir(&other);
    }

    #[test]
    fn a_stale_setup_folder_cannot_supply_or_supplement_a_payload() {
        let (dir, good) = scratch("stale", &[(EXE, "new")]);
        let (other, bad) = scratch("stale-bad", &[("readme.txt", "no exe")]);
        let root = dir.join("app");
        let stale = beside(&root, &format!("setup-{}", std::process::id()));
        std::fs::create_dir(&stale).unwrap();
        std::fs::write(stale.join(EXE), "old").unwrap();
        std::fs::write(stale.join("obsolete.txt"), "keep").unwrap();

        assert!(place(&bad, &root, &|_| {}).is_err());
        assert!(place(&good, &root, &|_| {}).is_err());
        assert!(!root.exists());
        assert_eq!(std::fs::read(stale.join("obsolete.txt")).unwrap(), b"keep");
        windows_install::remove_dir(&dir);
        windows_install::remove_dir(&other);
    }

    #[test]
    fn registration_failure_restores_the_previous_folder_or_absence() {
        let (dir, payload) = scratch("rollback", &[(EXE, "new")]);
        let root = dir.join("app");
        for replacing in [false, true] {
            if replacing {
                std::fs::create_dir(&root).unwrap();
                std::fs::write(root.join(EXE), "old").unwrap();
            }
            let result = place_and_register(&payload, &root, &|_| {}, || {
                assert_eq!(std::fs::read(root.join(EXE)).unwrap(), b"new");
                Err("registration failed".into())
            });
            assert_eq!(result, Err("registration failed".into()));
            if replacing {
                assert_eq!(std::fs::read(root.join(EXE)).unwrap(), b"old");
            } else {
                assert!(!root.exists());
            }
            assert!(left_beside(&root).is_empty());
        }
        windows_install::remove_dir(&dir);
    }

    #[test]
    fn install_never_replaces_a_folder_that_is_not_its_install() {
        let (dir, payload) = scratch("foreign", &[(EXE, "one")]);
        let documents = dir.join("documents");
        std::fs::create_dir_all(&documents).unwrap();
        std::fs::write(documents.join("thesis.txt"), "years of work").unwrap();
        let p = Product {
            name: format!("CodeNomad setup test {}", std::process::id()),
            id: format!(
                "{}.setup-test-{}",
                windows_install::APP_ID,
                std::process::id()
            ),
            version: "1.2.3".into(),
        };

        let refused = install_payload(&payload, &p, &documents, false, &|_| {});

        assert!(refused.is_err_and(|why| why.contains("holds files that are not")));
        assert_eq!(
            std::fs::read_to_string(documents.join("thesis.txt")).unwrap(),
            "years of work"
        );
        assert_eq!(left_beside(&documents), Vec::<String>::new());
        assert_eq!(windows_install::installed_root(&p), None);
        windows_install::remove_dir(&dir);
    }

    #[test]
    fn dir_is_absolute_and_spelled_as_windows_spells_it() {
        let p = Product::release("1.2.3");
        assert_eq!(folder(Some(Path::new(r"relative\app")), &p), None);
        for odd in [
            r"\\?\C:\Apps\Rune",
            r"\\.\C:\Apps\Rune",
            r"\Apps\Rune",
            r"C:Apps\Rune",
        ] {
            assert_eq!(folder(Some(Path::new(odd)), &p), None, "{odd}");
        }
        assert_eq!(
            folder(Some(Path::new(r"C:/Apps\.\CodeNomad\..\Rune\")), &p),
            Some(PathBuf::from(r"C:\Apps\Rune"))
        );
    }

    #[test]
    fn a_payload_without_the_application_leaves_the_install_as_it_was() {
        let (dir, good) = scratch("keep", &[(EXE, "one")]);
        let root = dir.join("app");
        place(&good, &root, &|_| {}).unwrap();
        let (other, bad) = scratch("keep-2", &[("readme.txt", "no exe")]);

        assert!(place(&bad, &root, &|_| {}).is_err());
        assert!(place(&[], &root, &|_| {}).is_err());
        assert!(place(b"not a zip", &root, &|_| {}).is_err());

        assert_eq!(std::fs::read_to_string(root.join(EXE)).unwrap(), "one");
        assert_eq!(left_beside(&root), Vec::<String>::new());
        windows_install::remove_dir(&dir);
        windows_install::remove_dir(&other);
    }
}
