#![forbid(unsafe_code)]
//! Signed desktop auto-updater engine aligned with `dev-docs/TAURI_UPDATER.md`.
//!
//! Decoupled from UI state so settings/info or startup hooks can check, stage, verify,
//! and launch updates without coupling renderer state to network or cryptographic code.

#[cfg(test)]
mod alpha_tests;
mod archive;
#[cfg(test)]
mod archive_tests;
mod free;
mod free_atom;
#[cfg(test)]
mod free_tests;
mod github;
#[cfg(test)]
mod ios_tests;
mod manifest;
mod minisign;
mod stage;
#[cfg(target_os = "windows")]
mod stage_cleanup;
#[cfg(test)]
mod tests;

use std::{
    ffi::OsString,
    fmt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

pub use archive::{
    DEFAULT_MAX_UNPACKED_BYTES, directory_is_writable, extract_macos_app_bundle,
    macos_app_bundle_from_exe, replace_file_atomically, swap_directory_atomically,
    validate_linux_appimage_target,
};
pub use github::{
    DEFAULT_GITHUB_API_BASE, DEFAULT_GITHUB_REPOSITORY, DiscoveredRelease,
    fetch_android_release_candidate, fetch_ios_release_candidate, fetch_release_candidate,
};
pub use manifest::{
    ANDROID_TARGET, GithubRelease, PreviewOrdering, RUNE_MANIFEST_FILENAME, RUNE_TARGET_SUFFIX,
    ReleaseCandidate, UpdateFeed, compare_versions, is_alpha_label, is_rune_target, parse_manifest,
    select_release_candidate, validate_update_url,
};
pub use minisign::{
    MinisignAlgorithm, MinisignPublicKey, MinisignSignature, VerifiedMinisign, parse_public_key,
    sha256_hex_lowercase, trusted_comment_version, verify_minisign,
};
pub use stage::{
    DEFAULT_MAX_ARTIFACT_BYTES, DEFAULT_MAX_MANIFEST_BYTES, PreparedInstall, build_installer_args,
    cleanup_staged, default_staging_root, execute_prepared_install, in_place_update_supported,
    launch_installer, prepare_install,
};
#[cfg(target_os = "windows")]
pub use stage_cleanup::cleanup_stale_stages;

static UPDATE_BUSY: AtomicBool = AtomicBool::new(false);

/// Process-wide guard ensuring only one update check/install sequence runs at a time.
#[derive(Debug)]
pub struct UpdateLease {
    _private: (),
}

impl UpdateLease {
    pub fn acquire() -> Result<Self, UpdateError> {
        UPDATE_BUSY
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| Self { _private: () })
            .map_err(|_| UpdateError::OperationInProgress)
    }
}

impl Drop for UpdateLease {
    fn drop(&mut self) {
        UPDATE_BUSY.store(false, Ordering::Release);
    }
}

/// Acquires the process-wide update operation lease.
pub fn acquire_update_lease() -> Result<UpdateLease, UpdateError> {
    UpdateLease::acquire()
}

/// Configuration for checking and verifying desktop updates.
#[derive(Clone, Debug)]
pub struct UpdaterConfig {
    /// Current installed application SemVer string (e.g. `1.2.0` or `1.2.0-dev.1`).
    pub current_version: String,
    /// HTTPS URL pointing to the Rune release's `latest-rune.json` manifest.
    pub manifest_url: String,
    /// Pinned base64-encoded minisign public key (2-line minisign pubkey format).
    pub public_key: String,
    /// Rune-specific target identifier inside `latest-rune.json` `platforms`
    /// (e.g. `windows-x86_64-rune`), intentionally distinct from Tauri's `windows-x86_64`
    /// NSIS target so Rune can never download or execute a Tauri installer.
    pub target: String,
    /// Expected release version selected from the feed. Mandatory when `preview_ordering`
    /// is set so both the manifest version and minisign `version:<v>` binding match the
    /// chosen release and cannot be downgraded to an older signed artifact.
    pub expected_version: Option<String>,
    /// Optional publication timestamps when evaluating a preview feed by publication order.
    pub preview_ordering: Option<PreviewOrdering>,
    /// Maximum accepted manifest byte count.
    pub max_manifest_bytes: usize,
    /// Maximum accepted installer artifact byte count.
    pub max_artifact_bytes: u64,
    require_signed_manifest: bool,
    /// Test-only loopback HTTP opt-in; production constructors always keep this `false`.
    allow_loopback_http: bool,
}

impl UpdaterConfig {
    /// Creates a fail-closed production updater configuration (HTTPS only).
    pub fn new(
        current_version: impl Into<String>,
        manifest_url: impl Into<String>,
        public_key: impl Into<String>,
    ) -> Result<Self, UpdateError> {
        let target = current_target().ok_or_else(|| UpdateError::UnsupportedPlatform {
            detail: format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
        })?;
        Ok(Self::for_target(
            current_version,
            manifest_url,
            public_key,
            target,
        ))
    }

    /// Creates a fail-closed updater configuration for an explicit platform target key.
    pub fn for_target(
        current_version: impl Into<String>,
        manifest_url: impl Into<String>,
        public_key: impl Into<String>,
        target: impl Into<String>,
    ) -> Self {
        Self {
            current_version: current_version.into(),
            manifest_url: manifest_url.into(),
            public_key: public_key.into(),
            target: target.into(),
            expected_version: None,
            preview_ordering: None,
            max_manifest_bytes: DEFAULT_MAX_MANIFEST_BYTES,
            max_artifact_bytes: DEFAULT_MAX_ARTIFACT_BYTES,
            require_signed_manifest: false,
            allow_loopback_http: false,
        }
    }

    /// Pins the expected candidate release version that both the manifest and minisign
    /// trusted comment (`version:<v>`) must match.
    pub fn with_expected_version(mut self, version: impl Into<String>) -> Self {
        self.expected_version = Some(version.into());
        self
    }

    /// Applies the release's version, ordering and manifest signature policy.
    pub fn with_release_candidate(mut self, candidate: &ReleaseCandidate) -> Self {
        self.expected_version = Some(candidate.version.clone());
        self.preview_ordering = candidate.preview_ordering.clone();
        self.require_signed_manifest = candidate.requires_signed_manifest();
        self
    }

    /// Configures preview publication ordering together with the mandatory expected release
    /// version selected from the release feed.
    pub fn with_preview_ordering(
        mut self,
        expected_version: impl Into<String>,
        ordering: PreviewOrdering,
    ) -> Self {
        self.expected_version = Some(expected_version.into());
        self.preview_ordering = Some(ordering);
        self
    }

    /// Enables HTTP strictly for loopback hosts inside unit/integration tests.
    #[cfg(test)]
    pub(crate) fn with_loopback_http_for_tests(mut self) -> Self {
        self.allow_loopback_http = true;
        self
    }

    pub(crate) fn allow_loopback_http(&self) -> bool {
        self.allow_loopback_http
    }
}

/// Verified metadata for a candidate release parsed from `latest.json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateInfo {
    pub version: String,
    pub target: String,
    pub url: String,
    pub signature: String,
    pub sha256: Option<String>,
    pub notes: Option<String>,
    pub pub_date: Option<String>,
}

/// Outcome of checking `latest.json` against the installed version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateCheckOutcome {
    UpToDate { current_version: String },
    Available(UpdateInfo),
}

/// Outcome of downloading and cryptographically verifying a staged update artifact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateStageOutcome {
    pub info: UpdateInfo,
    pub stage_directory: PathBuf,
    pub artifact_path: PathBuf,
    pub sha256: String,
    pub byte_len: u64,
    pub trusted_comment: String,
}

/// Options controlling silent handoff to the verified platform installer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallLaunchOptions {
    /// Current installed version (used on Windows to query the registered install root when
    /// `install_root` is omitted).
    pub current_version: String,
    /// Explicit absolute installation folder passed to `--dir`.
    pub install_root: Option<PathBuf>,
    /// Whether the installer should relaunch CodeNomad Rune after replacing files (`--launch`).
    pub relaunch_after_install: bool,
    /// Optional installer log file path (`--log`).
    pub log_path: Option<PathBuf>,
    /// Environment variables to preserve on the relaunched application (e.g. `CLI_CONFIG`,
    /// `CODENOMAD_PROFILE`, `CODENOMAD_UPDATE_CHANNEL`).
    pub relaunch_env: Vec<(OsString, OsString)>,
    /// Environment variables to remove before relaunching (e.g. transient restore/automation handoffs).
    pub relaunch_env_remove: Vec<OsString>,
}

impl InstallLaunchOptions {
    pub fn silent_update(current_version: impl Into<String>) -> Self {
        Self {
            current_version: current_version.into(),
            install_root: None,
            relaunch_after_install: true,
            log_path: None,
            relaunch_env: Vec::new(),
            relaunch_env_remove: Vec::new(),
        }
    }
}

/// Fail-closed updater error taxonomy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateError {
    OperationInProgress,
    UnsupportedPlatform {
        detail: String,
    },
    InvalidUrl {
        url: String,
        reason: String,
    },
    InvalidVersion {
        version: String,
    },
    InvalidManifest {
        reason: String,
    },
    TargetUnavailable {
        target: String,
    },
    DowngradeRefused {
        current: String,
        candidate: String,
    },
    InvalidPublicKey {
        reason: String,
    },
    InvalidSignature {
        reason: String,
    },
    SignatureVerificationFailed {
        reason: String,
    },
    ManifestVersionMismatch {
        expected: String,
        actual: String,
    },
    SignedVersionMismatch {
        expected: String,
        signed: Option<String>,
    },
    HashMismatch {
        expected: String,
        actual: String,
    },
    PayloadTooLarge {
        limit: u64,
        actual: u64,
    },
    Http {
        reason: String,
    },
    Io {
        reason: String,
    },
    InvalidInstallOption {
        reason: String,
    },
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OperationInProgress => f.write_str("An update operation is already running"),
            Self::UnsupportedPlatform { detail } => {
                write!(
                    f,
                    "Desktop auto-updater is unsupported on platform: {detail}"
                )
            }
            Self::InvalidUrl { url, reason } => write!(f, "Rejected update URL ({url}): {reason}"),
            Self::InvalidVersion { version } => write!(f, "Invalid SemVer version: {version}"),
            Self::InvalidManifest { reason } => write!(f, "Invalid update manifest: {reason}"),
            Self::TargetUnavailable { target } => {
                write!(f, "Update manifest does not contain target: {target}")
            }
            Self::DowngradeRefused { current, candidate } => {
                write!(f, "Refused downgrade from {current} to {candidate}")
            }
            Self::InvalidPublicKey { reason } => {
                write!(f, "Invalid updater public key: {reason}")
            }
            Self::InvalidSignature { reason } => write!(f, "Invalid updater signature: {reason}"),
            Self::SignatureVerificationFailed { reason } => {
                write!(f, "Updater signature verification failed: {reason}")
            }
            Self::ManifestVersionMismatch { expected, actual } => write!(
                f,
                "Manifest version ({actual}) does not match expected release version ({expected})"
            ),
            Self::SignedVersionMismatch { expected, signed } => match signed {
                Some(signed) => write!(
                    f,
                    "Signed update version ({signed}) does not match manifest version ({expected})"
                ),
                None => write!(
                    f,
                    "Updater signature trusted comment does not record version:{expected}"
                ),
            },
            Self::HashMismatch { expected, actual } => {
                write!(
                    f,
                    "Artifact SHA-256 mismatch: expected {expected}, got {actual}"
                )
            }
            Self::PayloadTooLarge { limit, actual } => {
                write!(
                    f,
                    "Update payload exceeded size limit ({actual} > {limit} bytes)"
                )
            }
            Self::Http { reason } => write!(f, "Update HTTP request failed: {reason}"),
            Self::Io { reason } => write!(f, "Update filesystem/process error: {reason}"),
            Self::InvalidInstallOption { reason } => {
                write!(f, "Invalid installer launch option: {reason}")
            }
        }
    }
}

impl std::error::Error for UpdateError {}

/// Maps the current compilation target to the Rune-specific `latest-rune.json` platform key.
/// Desktop keys carry the `-rune` suffix to distinguish them from Tauri payloads.
pub fn current_target() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Some("windows-x86_64-rune"),
        ("macos", "aarch64") => Some("darwin-aarch64-rune"),
        ("macos", "x86_64") => Some("darwin-x86_64-rune"),
        ("linux", "x86_64") => Some("linux-x86_64-rune"),
        ("linux", "aarch64") => Some("linux-aarch64-rune"),
        ("android", "aarch64") => Some(ANDROID_TARGET),
        _ => None,
    }
}

/// Validates that `preview_ordering` always carries a non-empty `expected_version`, and returns
/// the pinned expected version when present.
pub(crate) fn resolve_expected_version(
    config: &UpdaterConfig,
) -> Result<Option<&str>, UpdateError> {
    let expected = config
        .expected_version
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if config.preview_ordering.is_some() && expected.is_none() {
        return Err(UpdateError::InvalidManifest {
            reason: "preview_ordering requires expected_version to bind the selected release"
                .into(),
        });
    }
    Ok(expected)
}

/// Fetches `latest-rune.json`, validates its structure, Rune target entry, URL policy, public key,
/// expected version binding, signature header, and version monotonicity (refusing downgrades).
pub async fn check_for_update(config: &UpdaterConfig) -> Result<UpdateCheckOutcome, UpdateError> {
    let expected_version = resolve_expected_version(config)?;
    let pubkey = parse_public_key(&config.public_key)?;
    let require_signed_manifest = config.require_signed_manifest || config.target == ANDROID_TARGET;
    let body = stage::fetch_manifest(config).await?;
    if require_signed_manifest {
        let version = expected_version.ok_or_else(|| UpdateError::InvalidManifest {
            reason: "signed Rune manifest requires a pinned release version".into(),
        })?;
        let detached = stage::fetch_manifest_signature(config).await?;
        let signature =
            std::str::from_utf8(&detached).map_err(|err| UpdateError::InvalidSignature {
                reason: err.to_string(),
            })?;
        let verified = MinisignSignature::parse(signature)?.verify_bytes(&pubkey, &body)?;
        if verified.signed_version.as_deref() != Some(version) {
            return Err(UpdateError::SignedVersionMismatch {
                expected: version.to_string(),
                signed: verified.signed_version,
            });
        }
    }
    let info = parse_manifest(&body, &config.target, config.allow_loopback_http())?;
    if require_signed_manifest && info.sha256.is_none() {
        return Err(UpdateError::InvalidManifest {
            reason: "signed Rune manifest must contain a payload SHA-256".into(),
        });
    }
    if let Some(expected) = expected_version
        && info.version != expected
    {
        return Err(UpdateError::ManifestVersionMismatch {
            expected: expected.to_string(),
            actual: info.version,
        });
    }
    let sig = MinisignSignature::parse(&info.signature)?;
    let bound_version = expected_version.unwrap_or(&info.version);
    sig.check_header(&pubkey, bound_version)?;
    compare_versions(
        &config.current_version,
        &info,
        config.preview_ordering.as_ref(),
    )
}

/// Downloads the release artifact atomically into a private staging directory under
/// `staging_root`, verifies SHA-256 (when listed) and the full minisign Ed25519 signature
/// (both artifact signature and trusted-comment global signature + signed version) before
/// returning the staged path. Removes all staged files on any failure.
pub async fn download_and_verify(
    config: &UpdaterConfig,
    info: &UpdateInfo,
    staging_root: &Path,
) -> Result<UpdateStageOutcome, UpdateError> {
    stage::download_and_verify(config, info, staging_root, || Ok(())).await
}

/// As [`download_and_verify`], reporting each nonempty write. An error from the
/// callback cancels the download and removes the partial file.
pub async fn download_with_progress(
    config: &UpdaterConfig,
    info: &UpdateInfo,
    staging_root: &Path,
    progress: impl FnMut() -> Result<(), UpdateError>,
) -> Result<UpdateStageOutcome, UpdateError> {
    stage::download_and_verify(config, info, staging_root, progress).await
}
