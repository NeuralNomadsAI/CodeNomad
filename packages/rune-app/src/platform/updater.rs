//! Native update checks and desktop install controller for CodeNomad Rune.
//!
//! All manifest parsing, SemVer downgrade checks, minisign Ed25519 verification,
//! atomic staging, and silent installer handoff live in `codenomad-desktop-updater`.

use std::sync::OnceLock;
use std::time::Duration;

use crate::backend::Backend;
use codenomad_client::settings::info::metadata;

mod check;
mod handoff;
mod install;
#[cfg(not(mobile))]
pub(crate) mod remote;

pub use check::check_async;
pub(crate) use check::known_offer;
#[cfg(not(mobile))]
pub(crate) use handoff::cancel_pending_install;
pub(crate) use handoff::{
    finish_pending_install, has_pending_install, register_main_waker, take_shutdown_request,
};
pub use install::install_and_restart_async;

pub use codenomad_desktop_updater::{
    DEFAULT_GITHUB_API_BASE, DEFAULT_GITHUB_REPOSITORY, PreparedInstall, PreviewOrdering,
    UpdateCheckOutcome, UpdateError, UpdateFeed, UpdateInfo, UpdateLease, UpdaterConfig,
    acquire_update_lease, check_for_update, cleanup_staged, download_with_progress,
    execute_prepared_install, fetch_release_candidate, parse_public_key,
};
#[cfg(not(mobile))]
pub use codenomad_desktop_updater::{
    InstallLaunchOptions, default_staging_root, in_place_update_supported, prepare_install,
};
#[cfg(all(test, not(mobile)))]
pub use codenomad_desktop_updater::{RUNE_TARGET_SUFFIX, current_target, is_rune_target};

static HAS_VALID_PUBKEY: OnceLock<bool> = OnceLock::new();
#[cfg(not(mobile))]
static IN_PLACE_SUPPORTED: OnceLock<bool> = OnceLock::new();

/// Returns the application's release version label used for update checks.
pub fn current_app_version() -> &'static str {
    option_env!("CODENOMAD_RUNE_VERSION")
        .filter(|value| !value.is_empty())
        .unwrap_or(env!("CARGO_PKG_VERSION"))
}

/// Compile-time embedded minisign public key (`CODENOMAD_UPDATER_PUBKEY` or
/// `TAURI_UPDATER_PUBKEY`). Empty means unsigned build (in-place install disabled).
pub fn embedded_public_key() -> Option<&'static str> {
    option_env!("CODENOMAD_UPDATER_PUBKEY")
        .or(option_env!("TAURI_UPDATER_PUBKEY"))
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

/// Reports whether a syntactically valid minisign public key was embedded at build time.
pub fn has_valid_embedded_public_key() -> bool {
    *HAS_VALID_PUBKEY
        .get_or_init(|| embedded_public_key().is_some_and(|key| parse_public_key(key).is_ok()))
}

/// Reports whether this running executable is an installed bundle with a valid embedded
/// public key and therefore eligible for signed in-place replacement.
pub fn in_place_ready() -> bool {
    has_valid_embedded_public_key() && supported_for_current_install()
}

/// Builds a fail-closed production `UpdaterConfig` targeting this Rune build.
#[cfg(all(test, not(mobile)))]
pub fn default_config(
    manifest_url: impl Into<String>,
    public_key: impl Into<String>,
) -> Result<UpdaterConfig, UpdateError> {
    UpdaterConfig::new(current_app_version(), manifest_url, public_key)
}

/// Reports whether the running executable is a registered install eligible for
/// silent in-place update replacement. Result is cached for the process lifetime so
/// render passes never probe the filesystem or Windows registry.
pub fn supported_for_current_install() -> bool {
    // The activity attaches Android's installer after the app starts, so it is asked each time.
    #[cfg(mobile)]
    return super::mobile_install::ready();
    #[cfg(not(mobile))]
    *IN_PLACE_SUPPORTED.get_or_init(|| in_place_update_supported(current_app_version()))
}

/// GitHub `owner/repo` queried for Rune release manifests.
pub fn repository() -> String {
    std::env::var("CODENOMAD_GITHUB_REPO")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|repo| {
            let mut parts = repo.split('/');
            matches!(
                (parts.next(), parts.next(), parts.next()),
                (Some(owner), Some(name), None)
                    if !owner.is_empty()
                        && !name.is_empty()
                        && !owner.chars().any(char::is_whitespace)
                        && !name.chars().any(char::is_whitespace)
            )
        })
        .unwrap_or_else(|| DEFAULT_GITHUB_REPOSITORY.to_string())
}

/// Resolves the effective update feed from the saved preference or the installed build label.
pub fn resolve_feed(saved_feed: Option<&str>) -> UpdateFeed {
    UpdateFeed::resolve(
        saved_feed.and_then(UpdateFeed::parse),
        current_app_version(),
    )
}

pub(crate) fn install_source_allowed(
    base: &str,
    relayed: bool,
    local_request: Option<bool>,
) -> bool {
    if cfg!(mobile) {
        return true;
    }
    // Backend bases are normalized. The link helper also accepts HTTPS and wildcard hosts.
    !relayed
        && local_request != Some(false)
        && base.starts_with("http://")
        && !base.starts_with("http://0.0.0.0")
        && codenomad_client::http::is_loopback_http_url(base)
}

pub(crate) async fn reported_feed(backend: &Backend) -> Result<Option<UpdateFeed>, String> {
    let meta = tokio::time::timeout(Duration::from_secs(5), metadata(backend))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?;
    let local_request = meta.get("localRequest").map(|v| v.as_bool() == Some(true));
    if !install_source_allowed(&backend.base, backend.client.relayed(), local_request) {
        return Err("Desktop update requires a local request".into());
    }
    let Some(feed) = meta.get("updateFeed") else {
        return Ok(None);
    };
    feed.as_str()
        .and_then(UpdateFeed::parse)
        .map(Some)
        .ok_or_else(|| "Unknown update feed".into())
}

pub(crate) async fn offer_feed_matches(
    offer: UpdateFeed,
    backend: Option<&Backend>,
) -> Result<bool, String> {
    let reported = match backend {
        Some(backend) => reported_feed(backend).await?,
        None => None,
    };
    Ok(reported.unwrap_or_else(|| resolve_feed(None)) == offer)
}

/// Repository-bound fallback when the check has no verified Rune release URL.
pub fn release_fallback_url() -> String {
    let repo = repository();
    format!("https://github.com/{repo}/releases")
}

/// Verified update payload ready for download + minisign verification + installer handoff.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallableUpdate {
    pub manifest_url: String,
    pub expected_version: String,
    pub preview_ordering: Option<PreviewOrdering>,
    pub info: UpdateInfo,
}

/// Outcome of inspecting GitHub Releases for a Rune update on the resolved feed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedOffer {
    pub version: String,
    pub release_url: String,
    pub apk_url: Option<String>,
    pub feed: UpdateFeed,
    pub installable: Option<InstallableUpdate>,
}

impl VerifiedOffer {
    pub fn download_url(&self) -> &str {
        self.apk_url.as_deref().unwrap_or(&self.release_url)
    }
}

/// Asynchronous check result sent back to the UI thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckResult {
    UpToDate,
    Available(VerifiedOffer),
    Busy,
    Failed(String),
}

/// Asynchronous installation progress reported back to the UI thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallProgress {
    Downloading,
    Restarting,
    OfferChanged,
    Busy,
    Failed { reason: String, release_url: String },
}

#[cfg(test)]
pub(crate) fn lock_for_test() -> std::sync::MutexGuard<'static, ()> {
    static TEST_LOCK: OnceLock<std::sync::Mutex<()>> = OnceLock::new();
    TEST_LOCK
        .get_or_init(|| std::sync::Mutex::new(()))
        .lock()
        .unwrap_or_else(|err| err.into_inner())
}

#[cfg(test)]
pub(crate) fn fixture_offer(version: &str, feed: UpdateFeed) -> VerifiedOffer {
    let release_url =
        format!("https://github.com/{DEFAULT_GITHUB_REPOSITORY}/releases/tag/v{version}");
    VerifiedOffer {
        version: version.into(),
        release_url: release_url.clone(),
        apk_url: None,
        feed,
        installable: Some(InstallableUpdate {
            manifest_url: format!("{release_url}/latest-rune.json"),
            expected_version: version.into(),
            preview_ordering: None,
            info: UpdateInfo {
                version: version.into(),
                target: "windows-x86_64-rune".into(),
                url: format!("{release_url}/setup.exe"),
                signature: String::new(),
                notes: None,
                pub_date: None,
                sha256: None,
            },
        }),
    }
}

#[cfg(test)]
mod tests;
