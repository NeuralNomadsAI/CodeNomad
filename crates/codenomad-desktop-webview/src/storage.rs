//! Profile-scoped WebView storage parity with Tauri (`identity.rs`, `data_profile.rs`, `embedded_view.rs`).
use crate::ViewKind;
use sha2::{Digest, Sha256};
use std::path::{Component, Path, PathBuf};

pub const TAURI_STABLE_IDENTIFIER: &str = "ai.neuralnomads.codenomad.client";
pub const DEFAULT_PROFILE_KEY: &str = "stable";
pub const DEFAULT_PROFILE_NAME: &str = "default";
const DEFAULT_CONFIG: &str = "~/.config/codenomad/config.json";
const MAX_PROFILE_NAME: usize = 64;

#[cfg(windows)]
pub fn current_process_start_identity() -> Option<String> {
    use windows::Win32::{
        Foundation::FILETIME,
        System::Threading::{GetCurrentProcess, GetProcessTimes},
    };
    let (mut created, mut exit, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // The pseudo-handle is valid for this process and each output points to a distinct FILETIME.
    unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exit,
            &mut kernel,
            &mut user,
        )
    }
    .ok()?;
    let file_time = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
    // Match DateTime.UtcTicks in the Tauri/Electron client-state election.
    Some(format!("win32:{}", file_time + 504_911_232_000_000_000))
}

/// Profile + config scoped storage identity matching Tauri's `embedded_view::StorageIdentity`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorageIdentity {
    profile: String,
    config: String,
}

impl StorageIdentity {
    pub fn new(profile: impl Into<String>, config: impl Into<String>) -> Self {
        Self {
            profile: profile.into(),
            config: config.into(),
        }
    }

    /// 16-byte store identifier: SHA-256 over length-prefixed `[domain, profile, config]`.
    pub fn identifier(&self, domain: &str) -> [u8; 16] {
        let mut hash = Sha256::new();
        for part in [domain, self.profile.as_str(), self.config.as_str()] {
            hash.update((part.len() as u64).to_be_bytes());
            hash.update(part.as_bytes());
        }
        hash.finalize()[..16]
            .try_into()
            .expect("16-byte store identifier")
    }

    pub fn hex_id(&self, domain: &str) -> String {
        hex_encode(&self.identifier(domain))
    }

    /// Scoped storage directory directly under `webview_data_directory`, matching Tauri's
    /// `browser/shared-v1` (WebPreview) and isolated `sidecars/shared-v1` (SideCar).
    pub fn storage_dir(&self, webview_data_directory: &Path, kind: ViewKind) -> PathBuf {
        webview_data_directory
            .join(kind.folder_name())
            .join("shared-v1")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileScope {
    pub scoped: bool,
    pub suffix: String,
    pub scope_name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedStorage {
    pub profile: String,
    pub config_identity: String,
    pub scoped: bool,
    pub scope_name: String,
    /// Tauri-equivalent `webview_data_directory` (`...client-v2` or `...client-v2/scopes/<scope>`).
    pub webview_data_directory: PathBuf,
    /// File-backed storage folder (`<webview_data_directory>/browser/shared-v1` or `.../sidecars/shared-v1`).
    pub storage_directory: PathBuf,
    /// 16-byte persistent `WKWebsiteDataStore` identifier for macOS 14+.
    pub data_store_identifier: [u8; 16],
}

impl ResolvedStorage {
    /// The store of SideCars shown at their own address. Cookies ignore ports, so the store seeded
    /// with CodeNomad's session for proxied SideCars would send it to them.
    pub fn direct_sidecar(mut self) -> Self {
        self.storage_directory.set_file_name("direct-v1");
        self.data_store_identifier =
            StorageIdentity::new(self.profile.as_str(), self.config_identity.as_str())
                .identifier("sidecars/direct-v1");
        self
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn ascii_trim(value: &str) -> &str {
    value.trim_matches(|character: char| matches!(character, '\t' | '\n' | '\x0c' | '\r' | ' '))
}

/// Parses an explicit `CODENOMAD_PROFILE` value; `"default"` and `"stable"` map to `"stable"`.
pub fn parse_profile_name(raw: &str) -> Result<String, &'static str> {
    let trimmed = ascii_trim(raw);
    let valid = !trimmed.is_empty()
        && trimmed.len() <= MAX_PROFILE_NAME
        && trimmed.starts_with(|c: char| c.is_ascii_alphanumeric())
        && trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if !valid {
        return Err("Invalid CODENOMAD_PROFILE value");
    }
    Ok(if trimmed.eq_ignore_ascii_case(DEFAULT_PROFILE_NAME) {
        DEFAULT_PROFILE_KEY.to_owned()
    } else {
        trimmed.to_ascii_lowercase()
    })
}

/// Legacy `CODENOMAD_UPDATE_CHANNEL` normalization matching Tauri `data_profile::legacy_channel_key`.
pub fn legacy_channel_key(value: &str) -> String {
    let mut normalized = String::new();
    for ch in value.trim().chars() {
        let ch = ch.to_ascii_lowercase();
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
            normalized.push(ch);
        } else if !normalized.ends_with('-') {
            normalized.push('-');
        }
    }
    normalized
}

/// A pinned profile wins over the remembered and automatic choices for packaged launches.
pub fn resolve_explicit_profile_key(
    profile: Option<&str>,
    legacy_channel: Option<&str>,
    packaged: bool,
) -> Result<Option<String>, &'static str> {
    if let Some(raw) = profile.filter(|value| !ascii_trim(value).is_empty()) {
        return parse_profile_name(raw).map(Some);
    }
    if let Some(raw) = legacy_channel.filter(|value| !value.trim().is_empty()) {
        return Ok(Some(legacy_channel_key(raw)));
    }
    Ok((!packaged).then(|| "dev".to_owned()))
}

fn lexical_normalize(path: PathBuf) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if normalized.file_name().is_some() {
                    normalized.pop();
                } else if !normalized.has_root() {
                    normalized.push("..");
                }
            }
            value => normalized.push(value.as_os_str()),
        }
    }
    normalized
}

fn resolve_config_input(value: &str, cwd: &Path, home: &Path) -> PathBuf {
    let path = if value == "~" {
        home.to_path_buf()
    } else if let Some(rest) = value
        .strip_prefix("~/")
        .or_else(|| value.strip_prefix("~\\"))
    {
        home.join(rest)
    } else {
        let path = PathBuf::from(value);
        if path.is_absolute() {
            path
        } else {
            cwd.join(path)
        }
    };
    lexical_normalize(path)
}

/// Normalizes `CLI_CONFIG` identically to Tauri `identity::normalize_config_identity`.
pub fn normalize_config_identity_for_platform(
    raw: Option<&str>,
    cwd: &Path,
    home: &Path,
    windows_folding: bool,
) -> String {
    let path = config_identity_path(raw, cwd, home);
    let identity = path.to_string_lossy().into_owned();
    if windows_folding {
        identity.replace('/', "\\").to_ascii_lowercase()
    } else {
        identity
    }
}

pub fn config_identity_path(raw: Option<&str>, cwd: &Path, home: &Path) -> PathBuf {
    let value = raw
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(DEFAULT_CONFIG);
    let mut path = resolve_config_input(value, cwd, home);
    if path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
    {
        path.set_file_name("config.yaml");
    } else if !path.extension().is_some_and(|extension| {
        extension.eq_ignore_ascii_case("yaml") || extension.eq_ignore_ascii_case("yml")
    }) {
        path.push("config.yaml");
    }
    path
}

pub fn normalize_config_identity(raw: Option<&str>, cwd: &Path, home: &Path) -> String {
    normalize_config_identity_for_platform(raw, cwd, home, cfg!(windows))
}

/// Computes Tauri's `<key>-sha256(key + "\0" + config_identity)[0..16]` profile scope.
pub fn profile_scope(key: &str, config_identity: &str, default_identity: &str) -> ProfileScope {
    let digest = Sha256::digest(format!("{key}\0{config_identity}").as_bytes());
    let suffix = hex_encode(&digest[..8]);
    ProfileScope {
        scoped: key != DEFAULT_PROFILE_KEY || config_identity != default_identity,
        scope_name: format!("{key}-{suffix}"),
        suffix,
    }
}

/// Windows choices use Unicode case folding; storage scope hashes retain Tauri's ASCII fold.
pub fn profile_choice_key(config_identity: &str, windows: bool) -> String {
    let folded;
    let identity = if windows {
        folded = config_identity.to_lowercase();
        &folded
    } else {
        config_identity
    };
    hex_encode(&Sha256::digest(identity.as_bytes()))
}

/// Resolves Tauri-aligned WebView storage paths and macOS store identifier for explicit roots.
pub fn resolve_storage_for_platform(
    profile_key: &str,
    cli_config: Option<&str>,
    cwd: &Path,
    home: &Path,
    local_data: &Path,
    kind: ViewKind,
    windows_folding: bool,
) -> ResolvedStorage {
    let config_identity =
        normalize_config_identity_for_platform(cli_config, cwd, home, windows_folding);
    let default_identity = normalize_config_identity_for_platform(None, cwd, home, windows_folding);
    resolve_storage(
        profile_key,
        &config_identity,
        &default_identity,
        local_data,
        kind,
    )
}

pub fn resolve_storage(
    profile_key: &str,
    config_identity: &str,
    default_identity: &str,
    local_data: &Path,
    kind: ViewKind,
) -> ResolvedStorage {
    let ProfileScope {
        scoped, scope_name, ..
    } = profile_scope(profile_key, config_identity, default_identity);
    let webview_root = local_data.join(format!("{TAURI_STABLE_IDENTIFIER}-v2"));
    let webview_data_directory = if scoped {
        webview_root.join("scopes").join(&scope_name)
    } else {
        webview_root
    };
    let identity = StorageIdentity::new(profile_key, config_identity);
    let storage_directory = identity.storage_dir(&webview_data_directory, kind);
    let data_store_identifier = identity.identifier(kind.domain());
    ResolvedStorage {
        profile: profile_key.to_owned(),
        config_identity: config_identity.to_owned(),
        scoped,
        scope_name,
        webview_data_directory,
        storage_directory,
        data_store_identifier,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_and_named_profiles_match_tauri_browser_shared_v1_layout() {
        let home = Path::new("/home/dev");
        let local = Path::new("/home/dev/.local/share");

        let stable = resolve_storage_for_platform(
            "stable",
            None,
            home,
            home,
            local,
            ViewKind::WebPreview,
            false,
        );
        assert!(!stable.scoped);
        assert_eq!(
            stable.webview_data_directory,
            local.join("ai.neuralnomads.codenomad.client-v2")
        );
        assert_eq!(
            stable.storage_directory,
            local
                .join("ai.neuralnomads.codenomad.client-v2")
                .join("browser")
                .join("shared-v1")
        );

        let dev = resolve_storage_for_platform(
            "dev",
            None,
            home,
            home,
            local,
            ViewKind::WebPreview,
            false,
        );
        assert!(dev.scoped);
        assert_eq!(
            dev.webview_data_directory,
            local
                .join("ai.neuralnomads.codenomad.client-v2")
                .join("scopes")
                .join(&dev.scope_name)
        );
        assert_eq!(
            dev.storage_directory,
            dev.webview_data_directory.join("browser").join("shared-v1")
        );
    }

    #[test]
    fn windows_dev_profile_matches_exact_tauri_scope_hash_and_shared_v1_path() {
        // Verified against Tauri `identity::resolve_scope` for `C:\Users\Admin`.
        let config_identity = r"c:\users\admin\.config\codenomad\config.yaml";
        let scope = profile_scope("dev", config_identity, config_identity);
        assert!(scope.scoped);
        assert_eq!(scope.suffix, "6e9e384a83d5f6f0");
        assert_eq!(scope.scope_name, "dev-6e9e384a83d5f6f0");

        #[cfg(windows)]
        {
            let home = Path::new(r"C:\Users\Admin");
            let local = Path::new(r"C:\Users\Admin\AppData\Local");
            let dev = resolve_storage_for_platform(
                "dev",
                None,
                home,
                home,
                local,
                ViewKind::WebPreview,
                true,
            );
            assert_eq!(dev.scope_name, "dev-6e9e384a83d5f6f0");
            assert_eq!(
                dev.storage_directory,
                PathBuf::from(
                    r"C:\Users\Admin\AppData\Local\ai.neuralnomads.codenomad.client-v2\scopes\dev-6e9e384a83d5f6f0\browser\shared-v1"
                )
            );

            let stable = resolve_storage_for_platform(
                "stable",
                None,
                home,
                home,
                local,
                ViewKind::WebPreview,
                true,
            );
            assert!(!stable.scoped);
            assert_eq!(
                stable.storage_directory,
                PathBuf::from(
                    r"C:\Users\Admin\AppData\Local\ai.neuralnomads.codenomad.client-v2\browser\shared-v1"
                )
            );
        }
    }

    #[test]
    fn windows_choice_folds_unicode_without_changing_the_storage_scope() {
        let tauri = r"c:\users\Émile\.config\codenomad\config.yaml";
        let electron = r"c:\users\émile\.config\codenomad\config.yaml";
        assert_eq!(
            profile_choice_key(tauri, true),
            "6065f53296be20e8c1eb550104f76243ad1645cb34237f28e5d5b20f2e1aa5f0"
        );
        assert_eq!(
            profile_choice_key(tauri, true),
            profile_choice_key(electron, true)
        );
        assert_ne!(
            profile_scope("dev", tauri, tauri),
            profile_scope("dev", electron, electron)
        );
        assert_ne!(
            profile_choice_key(tauri, false),
            profile_choice_key(electron, false)
        );
    }

    #[test]
    fn sidecar_and_distinct_profiles_are_strictly_isolated_from_browser_shared_v1() {
        let home = Path::new("/Users/pascal");
        let local = Path::new("/Users/pascal/Library/Application Support");

        let preview = resolve_storage_for_platform(
            "dev",
            None,
            home,
            home,
            local,
            ViewKind::WebPreview,
            false,
        );
        let sidecar =
            resolve_storage_for_platform("dev", None, home, home, local, ViewKind::SideCar, false);
        let qa = resolve_storage_for_platform(
            "qa",
            None,
            home,
            home,
            local,
            ViewKind::WebPreview,
            false,
        );
        let custom_cfg = resolve_storage_for_platform(
            "stable",
            Some("/tmp/custom/config.json"),
            home,
            home,
            local,
            ViewKind::WebPreview,
            false,
        );

        assert_ne!(preview.storage_directory, sidecar.storage_directory);
        assert_ne!(preview.data_store_identifier, sidecar.data_store_identifier);
        assert!(
            sidecar
                .storage_directory
                .ends_with(Path::new("sidecars/shared-v1"))
        );
        let direct = sidecar.clone().direct_sidecar();
        assert!(
            direct
                .storage_directory
                .ends_with(Path::new("sidecars/direct-v1"))
        );
        assert_ne!(direct.data_store_identifier, sidecar.data_store_identifier);
        assert!(
            preview
                .storage_directory
                .ends_with(Path::new("browser/shared-v1"))
        );

        assert_ne!(preview.storage_directory, qa.storage_directory);
        assert_ne!(preview.data_store_identifier, qa.data_store_identifier);
        assert!(custom_cfg.scoped);
        assert_ne!(custom_cfg.storage_directory, preview.storage_directory);
    }

    #[test]
    fn config_json_and_yaml_share_one_macos_identifier_and_scope() {
        let cwd = Path::new("/work");
        let home = Path::new("/Users/pascal");
        let local = Path::new("/Users/pascal/Library/Application Support");
        let a = resolve_storage_for_platform(
            "dev",
            Some("config.json"),
            cwd,
            home,
            local,
            ViewKind::WebPreview,
            false,
        );
        let b = resolve_storage_for_platform(
            "dev",
            Some("./config.yaml"),
            cwd,
            home,
            local,
            ViewKind::WebPreview,
            false,
        );
        assert_eq!(a.config_identity, b.config_identity);
        assert_eq!(a.scope_name, b.scope_name);
        assert_eq!(a.data_store_identifier, b.data_store_identifier);
    }

    #[test]
    fn invalid_profile_fails_closed_without_polluting_default_profile() {
        assert_eq!(
            resolve_explicit_profile_key(Some("default"), None, true),
            Ok(Some("stable".into()))
        );
        assert_eq!(
            resolve_explicit_profile_key(Some("  Dev-2 "), None, true),
            Ok(Some("dev-2".into()))
        );
        assert_eq!(
            resolve_explicit_profile_key(None, Some("dev-v2"), true),
            Ok(Some("dev-v2".into()))
        );
        assert_eq!(
            resolve_explicit_profile_key(None, None, false),
            Ok(Some("dev".into()))
        );
        assert_eq!(resolve_explicit_profile_key(None, None, true), Ok(None));
        assert!(resolve_explicit_profile_key(Some("bad profile!"), None, true).is_err());
        assert!(resolve_explicit_profile_key(Some("../escape"), None, true).is_err());
    }
}
