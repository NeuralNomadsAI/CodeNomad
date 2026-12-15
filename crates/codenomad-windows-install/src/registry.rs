//! The install's keys, all under `HKEY_CURRENT_USER`: its Apps & features entry, and the
//! notification identities the application registers when it shows toasts.

use std::path::{Path, PathBuf};

use windows::UI::Notifications::ToastNotificationManager;
use windows::Win32::System::Com::CoIncrementMTAUsage;
use windows::core::HSTRING;
use windows_registry::{CURRENT_USER, Value};

use crate::{EXE, PUBLISHER, Product};

const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
const IDENTITIES: &str = r"Software\Classes\AppUserModelId";
const NOTIFICATION_SETTINGS: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Notifications\Settings";

fn entry_key(p: &Product) -> String {
    format!(r"{UNINSTALL}\{}", p.id)
}

/// Apps & features' entry: the name, version, publisher, icon and size, and the application
/// itself as the uninstaller (`--uninstall`; `--quiet` for a silent one). The entry has no Modify
/// or Repair: the setup installs over an install.
pub fn write_entry(p: &Product, root: &Path, size_kb: u32) -> Result<(), String> {
    let key = CURRENT_USER
        .create(entry_key(p))
        .map_err(|e| format!("uninstall entry: {e}"))?;
    write_entry_to(
        p,
        root,
        size_kb,
        |name| match key.get_value(name) {
            Ok(value) => Ok(Some(value)),
            Err(e) if e.code() == windows::Win32::Foundation::ERROR_FILE_NOT_FOUND.to_hresult() => {
                Ok(None)
            }
            Err(e) => Err(e.to_string()),
        },
        |name, value| {
            match value {
                Some(value) => key.set_value(name, value),
                None => key.remove_value(name),
            }
            .map_err(|e| e.to_string())
        },
    )
}

fn write_entry_to(
    p: &Product,
    root: &Path,
    size_kb: u32,
    read: impl Fn(&str) -> Result<Option<Value>, String>,
    mut write: impl FnMut(&str, Option<&Value>) -> Result<(), String>,
) -> Result<(), String> {
    let exe = root.join(EXE);
    let exe = exe.to_string_lossy();
    let strings = [
        ("DisplayName", p.name.clone()),
        ("DisplayVersion", p.version.clone()),
        ("DisplayIcon", format!("{exe},0")),
        ("Publisher", PUBLISHER.to_owned()),
        ("InstallLocation", root.to_string_lossy().into_owned()),
        ("UninstallString", format!("\"{exe}\" --uninstall")),
        (
            "QuietUninstallString",
            format!("\"{exe}\" --uninstall --quiet"),
        ),
    ];
    let numbers = [("NoModify", 1), ("NoRepair", 1), ("EstimatedSize", size_kb)];
    let values = strings
        .into_iter()
        .map(|(name, s)| (name, Value::from(s.as_str())))
        .chain(numbers.into_iter().map(|(name, n)| (name, Value::from(n))));
    // Keep the original value and type, including absence, for each successful write.
    let mut saved = Vec::new();
    for (name, value) in values {
        match read(name).and_then(|before| write(name, Some(&value)).map(|()| before)) {
            Ok(before) => saved.push((name, before)),
            Err(e) => {
                let mut why = format!("uninstall entry {name}: {e}");
                for (field, before) in saved.into_iter().rev() {
                    if let Err(e) = write(field, before.as_ref()) {
                        why.push_str(&format!("; couldn't restore uninstall entry {field}: {e}"));
                    }
                }
                return Err(why);
            }
        }
    }
    Ok(())
}

/// A detected legacy Tauri 1.x CodeNomad per-user NSIS installation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacyTauriInstall {
    pub root: PathBuf,
    pub exe: PathBuf,
    pub uninstall_exe: Option<PathBuf>,
}

/// Detects an existing per-user Tauri 1.x NSIS installation (`HKCU\...\Uninstall\CodeNomad`).
pub fn legacy_tauri_install() -> Option<LegacyTauriInstall> {
    let key = CURRENT_USER.open(format!(r"{UNINSTALL}\CodeNomad")).ok()?;
    let display = key.get_string("DisplayName").ok()?;
    if !display.eq_ignore_ascii_case("CodeNomad") {
        return None;
    }
    let publisher = key.get_string("Publisher").unwrap_or_default();
    if !publisher.eq_ignore_ascii_case(PUBLISHER) && !publisher.eq_ignore_ascii_case("CodeNomad") {
        return None;
    }
    let location = key.get_string("InstallLocation").ok()?;
    let root = PathBuf::from(location.trim().trim_matches('"'));
    if root.as_os_str().is_empty() || crate::root::check_folder(&root).is_err() {
        return None;
    }
    let exe = [crate::LEGACY_TAURI_EXE, crate::EXE]
        .into_iter()
        .map(|name| root.join(name))
        .find(|path| path.is_file())?;
    let uninstall_exe = key
        .get_string("UninstallString")
        .ok()
        .and_then(|raw| parse_uninstall_exe(&raw))
        .filter(|path| {
            path.is_file()
                && !crate::root::is_link(path)
                && path.parent().is_some_and(|p| crate::same_path(p, &root))
        });
    Some(LegacyTauriInstall {
        root,
        exe,
        uninstall_exe,
    })
}

pub(crate) fn remove_legacy_tauri_entry() -> Option<String> {
    let key = format!(r"{UNINSTALL}\CodeNomad");
    CURRENT_USER.open(&key).ok()?;
    CURRENT_USER
        .remove_tree(&key)
        .ok()
        .map(|()| format!("removed HKCU\\{key}"))
}

pub(crate) fn parse_uninstall_exe(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix('"') {
        let end = rest.find('"')?;
        return Some(PathBuf::from(&rest[..end]));
    }
    let lower = trimmed.to_ascii_lowercase();
    let idx = lower.find(".exe")?;
    Some(PathBuf::from(&trimmed[..idx + 4]))
}

pub fn entry_root(p: &Product) -> Option<PathBuf> {
    let location = CURRENT_USER
        .open(entry_key(p))
        .ok()?
        .get_string("InstallLocation")
        .ok()?;
    (!location.is_empty()).then(|| PathBuf::from(location))
}

pub fn remove_entry(p: &Product) -> Option<String> {
    let key = entry_key(p);
    CURRENT_USER.open(&key).ok()?;
    CURRENT_USER
        .remove_tree(&key)
        .ok()
        .map(|()| format!("removed HKCU\\{key}"))
}

/// The identities the application registered for its toasts (`<id>`, and `<id>.scope.<profile>`
/// for a named profile), the notification settings Windows keeps for each, and their toasts in
/// the notification center, which keeps them after the application goes.
pub fn remove_identities(p: &Product) -> Vec<String> {
    let scoped = format!("{}.scope.", p.id);
    let ours = |name: &String| *name == p.id || name.starts_with(&scoped);
    let mut done = Vec::new();
    for parent in [IDENTITIES, NOTIFICATION_SETTINGS] {
        let Ok(key) = CURRENT_USER.open(parent) else {
            continue;
        };
        let Ok(names) = key.keys() else {
            continue;
        };
        for name in names.filter(ours).collect::<Vec<_>>() {
            if parent == IDENTITIES {
                keep_windows_runtime();
                let id = HSTRING::from(&name);
                _ = ToastNotificationManager::History().and_then(|h| h.ClearWithId(&id));
            }
            let key = format!(r"{parent}\{name}");
            if CURRENT_USER.remove_tree(&key).is_ok() {
                done.push(format!("removed HKCU\\{key}"));
            }
        }
    }
    done
}

/// Keeps COM up for the rest of the process before the first Windows Runtime call. The `windows`
/// crate caches each activation factory for the process's life; a factory obtained while one
/// thread's stay was all that kept COM up would outlive it (`shortcut::Com` leaves when dropped)
/// and the next call would use it after COM unloaded. The usage is never given back.
fn keep_windows_runtime() {
    static KEPT: std::sync::Once = std::sync::Once::new();
    // SAFETY: no preconditions; the cookie is deliberately never released.
    KEPT.call_once(|| _ = unsafe { CoIncrementMTAUsage() });
}

#[test]
fn failed_entry_write_restores_types_and_removes_new_values() {
    use std::{cell::RefCell, collections::BTreeMap};

    let before = BTreeMap::from([
        ("DisplayVersion".to_owned(), Value::from("old")),
        ("InstallLocation".to_owned(), Value::from([1u8, 2, 3])),
        ("NoModify".to_owned(), Value::from(7u32)),
    ]);
    let fields = RefCell::new(before.clone());
    let result = write_entry_to(
        &Product::release("new"),
        Path::new("app"),
        123,
        |name| Ok(fields.borrow().get(name).cloned()),
        |name, value| {
            let mut fields = fields.borrow_mut();
            if name == "EstimatedSize" {
                assert_eq!(fields["DisplayVersion"], Value::from("new"));
                assert_eq!(fields["InstallLocation"], Value::from("app"));
                assert_eq!(fields["NoModify"], Value::from(1u32));
                assert_eq!(fields["NoRepair"], Value::from(1u32));
                return Err("full".into());
            }
            if let Some(value) = value {
                fields.insert(name.to_owned(), value.clone());
            } else {
                fields.remove(name);
            }
            Ok(())
        },
    );
    assert_eq!(result.unwrap_err(), "uninstall entry EstimatedSize: full");
    assert_eq!(fields.into_inner(), before);
}
