//! Profile-scoped WebView storage parity with Tauri (`identity.rs`, `data_profile.rs`, `embedded_view.rs`).
use crate::{ViewKind, WebViewError};
use sha2::{Digest, Sha256};
use std::path::{Component, Path, PathBuf};

pub const TAURI_STABLE_IDENTIFIER: &str = "ai.neuralnomads.codenomad.client";
pub const DEFAULT_PROFILE_KEY: &str = "stable";
pub const DEFAULT_PROFILE_NAME: &str = "default";
const DEFAULT_CONFIG: &str = "~/.config/codenomad/config.json";
const MAX_PROFILE_NAME: usize = 64;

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
    let lower = ascii_trim(raw).to_ascii_lowercase();
    let valid = !lower.is_empty()
        && lower.len() <= MAX_PROFILE_NAME
        && lower.starts_with(|c: char| c.is_ascii_alphanumeric())
        && lower
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if !valid {
        return Err("Invalid CODENOMAD_PROFILE value");
    }
    Ok(if lower == DEFAULT_PROFILE_NAME {
        DEFAULT_PROFILE_KEY.to_owned()
    } else {
        lower
    })
}

/// Legacy `CODENOMAD_UPDATE_CHANNEL` normalization matching Tauri `data_profile::legacy_channel_key`.
pub fn legacy_channel_key(value: &str) -> String {
    let mut normalized = String::new();
    for ch in value.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
            normalized.push(ch);
        } else if !normalized.ends_with('-') {
            normalized.push('-');
        }
    }
    normalized
}

/// Resolves the profile storage key with Tauri's exact precedence (`CODENOMAD_PROFILE`,
/// `CODENOMAD_UPDATE_CHANNEL`, unpackaged `dev`, default `stable`). Invalid explicit values fail closed.
pub fn resolve_profile_key(
    profile: Option<&str>,
    legacy_channel: Option<&str>,
    packaged: bool,
) -> Result<String, &'static str> {
    if let Some(raw) = profile.filter(|value| !ascii_trim(value).is_empty()) {
        return parse_profile_name(raw);
    }
    if let Some(raw) = legacy_channel.filter(|value| !value.trim().is_empty()) {
        let key = legacy_channel_key(raw);
        if key.is_empty() {
            return Err("Invalid CODENOMAD_UPDATE_CHANNEL value");
        }
        return Ok(key);
    }
    Ok(if packaged {
        DEFAULT_PROFILE_KEY.to_owned()
    } else {
        "dev".to_owned()
    })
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
    let identity = path.to_string_lossy().into_owned();
    if windows_folding {
        identity.replace('/', "\\").to_ascii_lowercase()
    } else {
        identity
    }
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
    let ProfileScope {
        scoped, scope_name, ..
    } = profile_scope(profile_key, &config_identity, &default_identity);
    let webview_root = local_data.join(format!("{TAURI_STABLE_IDENTIFIER}-v2"));
    let webview_data_directory = if scoped {
        webview_root.join("scopes").join(&scope_name)
    } else {
        webview_root
    };
    let identity = StorageIdentity::new(profile_key, config_identity.clone());
    let storage_directory = identity.storage_dir(&webview_data_directory, kind);
    let data_store_identifier = identity.identifier(kind.domain());
    ResolvedStorage {
        profile: profile_key.to_owned(),
        config_identity,
        scoped,
        scope_name,
        webview_data_directory,
        storage_directory,
        data_store_identifier,
    }
}

fn current_home() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        if let Some(dir) = std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        {
            return Some(dir);
        }
        let drive = std::env::var("HOMEDRIVE").ok()?;
        let path = std::env::var("HOMEPATH").ok()?;
        let combined = PathBuf::from(format!("{drive}{path}"));
        combined.is_absolute().then_some(combined)
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    }
}

fn current_local_data_dir(home: &Path) -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join("AppData").join("Local"))
    }
    #[cfg(target_os = "macos")]
    {
        home.join("Library").join("Application Support")
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".local").join("share"))
    }
}

/// Resolves Tauri-aligned WebView storage for the running desktop process.
pub fn resolve_current_storage(
    profile_env: Option<&str>,
    legacy_channel_env: Option<&str>,
    cli_config_env: Option<&str>,
    packaged: bool,
    kind: ViewKind,
) -> Result<ResolvedStorage, WebViewError> {
    let profile_key = resolve_profile_key(profile_env, legacy_channel_env, packaged)
        .map_err(|_| WebViewError::StorageInitFailed)?;
    let cwd = std::env::current_dir().unwrap_or_default();
    let home = current_home().unwrap_or_else(|| cwd.clone());
    let local_data = current_local_data_dir(&home);
    Ok(resolve_storage_for_platform(
        &profile_key,
        cli_config_env,
        &cwd,
        &home,
        &local_data,
        kind,
        cfg!(windows),
    ))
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
            resolve_profile_key(Some("default"), None, true),
            Ok("stable".into())
        );
        assert_eq!(
            resolve_profile_key(Some("  Dev-2 "), None, true),
            Ok("dev-2".into())
        );
        assert_eq!(
            resolve_profile_key(None, Some("dev-v2"), true),
            Ok("dev-v2".into())
        );
        assert_eq!(resolve_profile_key(None, None, false), Ok("dev".into()));
        assert_eq!(resolve_profile_key(None, None, true), Ok("stable".into()));
        assert!(resolve_profile_key(Some("bad profile!"), None, true).is_err());
        assert!(resolve_profile_key(Some("../escape"), None, true).is_err());
    }
}
