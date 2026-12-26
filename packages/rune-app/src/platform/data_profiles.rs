//! Desktop data-profile discovery, next-launch selection and safe cleanup
//! mirroring `dev-docs/DESKTOP_DATA_PROFILES.md`.
mod inspect;
mod manage;
#[cfg(not(mobile))]
pub(crate) mod presence;
mod relaunch;
mod selection;
#[cfg(test)]
mod tests;
mod transition;

use codenomad_desktop_webview::{
    DEFAULT_PROFILE_KEY, DEFAULT_PROFILE_NAME, TAURI_STABLE_IDENTIFIER, parse_profile_name,
};
use inspect::non_linked_dir;
#[cfg(all(test, not(mobile)))]
use inspect::rune_scope_status;
#[cfg(not(mobile))]
use inspect::{lock_status, parse_scope_dir_name};
#[cfg(all(test, not(mobile)))]
use manage::delete_in_roots;
use selection::Selection;
use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
};

pub(crate) use inspect::linked;
#[cfg(not(mobile))]
pub(crate) use manage::{choose_next_launch, delete_profile, list};
#[cfg(not(mobile))]
pub(super) use relaunch::cancel_relaunch;
pub(crate) use relaunch::finish_relaunch;
#[cfg(not(mobile))]
pub(crate) use relaunch::relaunch;

#[cfg(not(mobile))]
pub(crate) const AUTOMATION_PROFILE: &str = "RUNE_AUTOMATION_PROFILE";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProfileStatus {
    Available,
    InUse,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CurrentProfileInfo {
    pub name: String,
    pub size_bytes: u64,
    pub size_complete: bool,
    pub created_at_ms: Option<u64>,
    pub last_used_at_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OtherProfileInfo {
    pub id: String,
    pub name: String,
    pub scope_dir_name: Option<String>,
    pub is_default: bool,
    pub selectable: bool,
    pub status: ProfileStatus,
    pub size_bytes: u64,
    pub size_complete: bool,
    pub created_at_ms: Option<u64>,
    pub last_used_at_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProfileListing {
    pub current: CurrentProfileInfo,
    pub next_launch: Option<String>,
    pub pinned: bool,
    pub profiles: Vec<OtherProfileInfo>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChooseOutcome {
    Updated,
    Pinned,
    Invalid,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DeleteOutcome {
    Deleted,
    InUse,
    Missing,
    Failed,
}

pub(crate) fn display_key(key: &str) -> &str {
    if key == DEFAULT_PROFILE_KEY {
        DEFAULT_PROFILE_NAME
    } else {
        key
    }
}

pub(crate) fn normalize_profile_input(raw: &str) -> Option<String> {
    let key = parse_profile_name(raw).ok()?;
    Some(display_key(&key).to_owned())
}

pub(crate) struct ActiveProfile {
    pub(crate) key: String,
    pinned: bool,
    selection: Selection,
    roots: Roots,
    pub(crate) home: PathBuf,
    pub(crate) config_file: PathBuf,
    #[cfg(not(mobile))]
    local_data: PathBuf,
}

impl ActiveProfile {
    pub(crate) fn config_identity(&self) -> &str {
        &self.selection.config_identity
    }

    pub(crate) fn default_identity(&self) -> &str {
        &self.selection.default_identity
    }

    pub(crate) fn scope_dir(&self) -> Option<String> {
        self.selection.scope_dir(&self.key)
    }

    #[cfg(not(mobile))]
    pub(crate) fn automation_key(&self) -> Option<&str> {
        (!self.pinned).then_some(&self.key)
    }

    #[cfg(not(test))]
    pub(crate) fn scoped_client_state(&self) -> Option<PathBuf> {
        Some(
            self.roots
                .electron_base
                .join("scopes")
                .join(self.scope_dir()?)
                .join("client-state/client-state.json"),
        )
    }

    #[cfg(all(not(test), not(mobile)))]
    pub(crate) fn tauri_client_state_sources(&self) -> Vec<PathBuf> {
        if self.key.starts_with("trial-") || self.key.starts_with("compare-") {
            return Vec::new();
        }
        match self.scoped_client_state() {
            Some(path) => vec![path],
            None => self.selection.default_state_files.to_vec(),
        }
    }

    #[cfg(not(test))]
    pub(crate) fn visit_solid_state_files(&self, mut visit: impl FnMut(&[u8])) {
        if self.key.starts_with("trial-") || self.key.starts_with("compare-") {
            return;
        }
        let paths = if let Some(scope) = self.scope_dir() {
            let root = self.roots.electron_base.join("scopes").join(scope);
            vec![
                root.join("client-state/client-state.json"),
                root.join("client-state.json"),
            ]
        } else {
            let mut paths = vec![
                self.home
                    .join(".codenomad/client-state/v3/client-state.json"),
            ];
            paths.extend(self.selection.default_state_files.iter().cloned());
            paths
        };
        for path in paths {
            if let Some((bytes, _)) = selection::read_bounded(&path, transition::STATE_LIMIT) {
                visit(&bytes);
            }
        }
    }

    #[cfg(not(mobile))]
    pub(crate) fn storage(
        &self,
        kind: codenomad_desktop_webview::ViewKind,
    ) -> codenomad_desktop_webview::ResolvedStorage {
        codenomad_desktop_webview::resolve_storage(
            &self.key,
            self.config_identity(),
            self.default_identity(),
            &self.local_data,
            kind,
        )
    }
}

/// Freeze the selected profile before the singleton, backend or any WebView opens.
pub(crate) fn active() -> Result<&'static ActiveProfile, &'static str> {
    static ACTIVE: OnceLock<Result<ActiveProfile, &'static str>> = OnceLock::new();
    ACTIVE
        .get_or_init(resolve_active)
        .as_ref()
        .map_err(|error| *error)
}

fn resolve_active() -> Result<ActiveProfile, &'static str> {
    let cwd = std::env::current_dir().map_err(|_| "Desktop working directory unavailable")?;
    let home = (if cfg!(windows) {
        std::env::home_dir()
    } else {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .or_else(std::env::home_dir)
    })
    .filter(|home| home.is_absolute())
    .ok_or("User home directory unavailable")?;
    let (electron_base, local_data, tauri_data_parent) = desktop_roots(&home);
    let config = super::setting("CLI_CONFIG");
    let config_file =
        codenomad_desktop_webview::storage::config_identity_path(config.as_deref(), &cwd, &home);
    let selection = Selection::new(
        config.as_deref(),
        &cwd,
        &home,
        electron_base.clone(),
        &tauri_data_parent,
    );
    #[cfg(not(mobile))]
    let restart_key = super::automation::has_valid_relaunch_handoff()
        .then(|| super::setting(AUTOMATION_PROFILE))
        .flatten()
        .or_else(|| {
            use super::storage::windows::Start;
            let args = std::env::args().skip(1).collect::<Vec<_>>();
            matches!(Start::from_args(&args), Some(Start::Restore { .. }))
                .then(|| super::setting("RUNE_RESTORE_PROFILE"))
                .flatten()
        });
    #[cfg(mobile)]
    let restart_key: Option<String> = None;
    let (key, pinned) = if let Some(key) = restart_key {
        (parse_profile_name(&key)?, false)
    } else {
        selection.resolve(
            super::setting("CODENOMAD_PROFILE").as_deref(),
            super::setting("CODENOMAD_UPDATE_CHANNEL").as_deref(),
            !cfg!(debug_assertions),
        )?
    };
    let roots = Roots {
        electron_base,
        webview_root: local_data.join(format!("{TAURI_STABLE_IDENTIFIER}-v2")),
        tauri_data_parent,
    };
    Ok(ActiveProfile {
        key,
        pinned,
        selection,
        roots,
        home,
        config_file,
        #[cfg(not(mobile))]
        local_data,
    })
}

#[derive(Clone, Debug)]
struct Roots {
    electron_base: PathBuf,
    webview_root: PathBuf,
    tauri_data_parent: PathBuf,
}

impl Roots {
    fn rune_state_root(&self) -> PathBuf {
        self.webview_root.with_file_name("CodeNomad").join("rune")
    }
}

fn desktop_roots(home: &Path) -> (PathBuf, PathBuf, PathBuf) {
    desktop_roots_with(home, |name| std::env::var_os(name).map(PathBuf::from))
}

fn desktop_roots_with(
    home: &Path,
    #[cfg_attr(target_os = "macos", allow(unused_variables))] configured: impl Fn(
        &str,
    )
        -> Option<PathBuf>,
) -> (PathBuf, PathBuf, PathBuf) {
    #[cfg(target_os = "windows")]
    {
        let appdata = configured("APPDATA")
            .filter(|dir| dir.is_absolute())
            .unwrap_or_else(|| home.join("AppData/Roaming"));
        let local = configured("LOCALAPPDATA")
            .filter(|dir| dir.is_absolute())
            .unwrap_or_else(|| home.join("AppData/Local"));
        (appdata.join("CodeNomad"), local, appdata)
    }
    #[cfg(target_os = "macos")]
    {
        let app_support = home.join("Library/Application Support");
        (
            app_support.join("CodeNomad"),
            app_support.clone(),
            app_support,
        )
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let config_dir = configured("XDG_CONFIG_HOME")
            .filter(|dir| dir.is_absolute())
            .unwrap_or_else(|| home.join(".config"));
        let local = configured("XDG_DATA_HOME")
            .filter(|dir| dir.is_absolute())
            .unwrap_or_else(|| home.join(".local/share"));
        (config_dir.join("CodeNomad"), local.clone(), local)
    }
}

pub(crate) fn format_size(bytes: u64, locale: &str) -> String {
    let units = if locale.starts_with("fr") {
        ["o", "ko", "Mo", "Go", "To"]
    } else {
        ["B", "KB", "MB", "GB", "TB"]
    };
    let mut value = bytes as f64;
    let mut idx = 0usize;
    while value >= 1000.0 && idx + 1 < units.len() {
        value /= 1000.0;
        idx += 1;
    }
    if idx == 0 {
        format!("{bytes} {}", units[0])
    } else {
        let formatted = format!("{value:.1}");
        let formatted = if locale.starts_with("fr") || locale == "pt-BR" {
            formatted.replace('.', ",")
        } else {
            formatted
        };
        format!("{formatted} {}", units[idx])
    }
}
