//! Atomic HTTPS download, streaming SHA-256 + minisign verification, staging cleanup,
//! and silent Windows installer handoff (`codenomad-rune-setup.exe`).

use std::{
    ffi::OsString,
    fs::{self, OpenOptions},
    io::Write as _,
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use ring::digest::{Context as DigestContext, SHA256};

use super::{
    InstallLaunchOptions, UpdateError, UpdateInfo, UpdateStageOutcome, UpdaterConfig,
    manifest::{compare_versions, is_rune_target, validate_update_url},
    minisign::{
        Blake2b512, MinisignAlgorithm, MinisignPublicKey, MinisignSignature, encode_lower_hex,
    },
    resolve_expected_version,
};

/// Default upper bound for `latest.json` downloads (1 MiB).
pub const DEFAULT_MAX_MANIFEST_BYTES: usize = 1024 * 1024;
/// Default upper bound for installer downloads (512 MiB).
pub const DEFAULT_MAX_ARTIFACT_BYTES: u64 = 512 * 1024 * 1024;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const READ_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_REDIRECTS: usize = 5;

static STAGE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Returns `true` when the running executable belongs to a writable installed bundle
/// (Windows registered per-user install, macOS `.app` bundle, or Linux `APPIMAGE`)
/// that supports silent in-place replacement (per `dev-docs/TAURI_UPDATER.md`).
/// Unpacked archives and local build outputs return `false`.
pub fn in_place_update_supported(current_version: &str) -> bool {
    #[cfg(target_os = "windows")]
    {
        let Ok(current_exe) = std::env::current_exe() else {
            return false;
        };
        let Some(exe_dir) = current_exe.parent() else {
            return false;
        };
        let product = codenomad_windows_install::Product::release(current_version);
        let Some(root) = codenomad_windows_install::installed_root(&product) else {
            return false;
        };
        codenomad_windows_install::same_path(exe_dir, &root)
    }
    #[cfg(target_os = "macos")]
    {
        let _ = current_version;
        let Ok(current_exe) = std::env::current_exe() else {
            return false;
        };
        let Some(app_bundle) = super::archive::macos_app_bundle_from_exe(&current_exe) else {
            return false;
        };
        let Ok(bundle_meta) = fs::symlink_metadata(&app_bundle) else {
            return false;
        };
        if bundle_meta.file_type().is_symlink() || !bundle_meta.file_type().is_dir() {
            return false;
        }
        let Some(parent) = app_bundle.parent() else {
            return false;
        };
        super::archive::directory_is_writable(parent)
            && super::archive::directory_is_writable(&app_bundle)
    }
    #[cfg(target_os = "linux")]
    {
        let _ = current_version;
        current_appimage()
            .as_deref()
            .and_then(|path| path.parent())
            .is_some_and(super::archive::directory_is_writable)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = current_version;
        false
    }
}

#[cfg(target_os = "linux")]
fn current_appimage() -> Option<PathBuf> {
    mounted_appimage(
        &std::env::current_exe().ok()?,
        &PathBuf::from(std::env::var_os("APPDIR")?),
        &PathBuf::from(std::env::var_os("APPIMAGE")?),
    )
}

// An AppImage terminal can pass its own APPIMAGE and APPDIR to an unpacked build.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn mounted_appimage(
    exe: &std::path::Path,
    appdir: &std::path::Path,
    image: &std::path::Path,
) -> Option<PathBuf> {
    if !appdir.is_absolute()
        || appdir
            .components()
            .any(|part| part == std::path::Component::ParentDir)
    {
        return None;
    }
    let mount = fs::canonicalize(appdir).ok()?;
    if !mount.is_dir() || !fs::canonicalize(exe).ok()?.starts_with(&mount) {
        return None;
    }
    super::archive::validate_linux_appimage_target(image).ok()
}

/// Default temporary staging root under the OS temp folder.
pub fn default_staging_root() -> PathBuf {
    std::env::temp_dir().join("codenomad-rune-updates")
}

/// Removes a staged update directory when the caller cancels or finishes installation.
pub fn cleanup_staged(staged: &UpdateStageOutcome) -> Result<(), UpdateError> {
    if staged.stage_directory.exists() {
        fs::remove_dir_all(&staged.stage_directory).map_err(|err| UpdateError::Io {
            reason: format!("failed to clean staged directory: {err}"),
        })?;
    }
    Ok(())
}

pub(crate) async fn fetch_manifest(config: &UpdaterConfig) -> Result<Vec<u8>, UpdateError> {
    let url = validate_update_url(&config.manifest_url, config.allow_loopback_http())?;
    fetch_manifest_file(config, url).await
}

pub(crate) async fn fetch_manifest_signature(
    config: &UpdaterConfig,
) -> Result<Vec<u8>, UpdateError> {
    let mut url = validate_update_url(&config.manifest_url, config.allow_loopback_http())?;
    url.set_path(&format!("{}.sig", url.path()));
    fetch_manifest_file(config, url).await
}

async fn fetch_manifest_file(
    config: &UpdaterConfig,
    url: url::Url,
) -> Result<Vec<u8>, UpdateError> {
    let client = build_http_client(config.allow_loopback_http(), &config.current_version)?;
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|err| UpdateError::Http {
            reason: err.to_string(),
        })?;
    if !response.status().is_success() {
        return Err(UpdateError::Http {
            reason: format!("manifest request returned HTTP {}", response.status()),
        });
    }
    let limit = config.max_manifest_bytes as u64;
    if let Some(expected_len) = response.content_length()
        && expected_len > limit
    {
        return Err(UpdateError::PayloadTooLarge {
            limit,
            actual: expected_len,
        });
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|err| UpdateError::Http {
        reason: err.to_string(),
    })? {
        let next_len = bytes.len().saturating_add(chunk.len());
        if next_len > config.max_manifest_bytes {
            return Err(UpdateError::PayloadTooLarge {
                limit,
                actual: next_len as u64,
            });
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub(crate) async fn download_and_verify(
    config: &UpdaterConfig,
    info: &UpdateInfo,
    staging_root: &Path,
) -> Result<UpdateStageOutcome, UpdateError> {
    // Fail closed on target, expected version, key, signature header, and URL BEFORE networking.
    if !is_rune_target(&info.target) || info.target != config.target {
        return Err(UpdateError::UnsupportedPlatform {
            detail: format!("unexpected updater target: {}", info.target),
        });
    }
    let expected_version = resolve_expected_version(config)?;
    if let Some(expected) = expected_version
        && info.version != expected
    {
        return Err(UpdateError::ManifestVersionMismatch {
            expected: expected.to_string(),
            actual: info.version.clone(),
        });
    }
    let bound_version = expected_version.unwrap_or(&info.version);
    let pubkey = MinisignPublicKey::parse(&config.public_key)?;
    let sig = MinisignSignature::parse(&info.signature)?;
    sig.check_header(&pubkey, bound_version)?;
    compare_versions(
        &config.current_version,
        info,
        config.preview_ordering.as_ref(),
    )?;
    let artifact_url = validate_update_url(&info.url, config.allow_loopback_http())?;

    let stage_guard = StageDirGuard::create_under(staging_root)?;
    let part_path = stage_guard.path().join("payload.part");

    let client = build_http_client(config.allow_loopback_http(), &config.current_version)?;
    let mut response = client
        .get(artifact_url)
        .send()
        .await
        .map_err(|err| UpdateError::Http {
            reason: err.to_string(),
        })?;
    if !response.status().is_success() {
        return Err(UpdateError::Http {
            reason: format!("artifact download returned HTTP {}", response.status()),
        });
    }
    if let Some(expected_len) = response.content_length()
        && expected_len > config.max_artifact_bytes
    {
        return Err(UpdateError::PayloadTooLarge {
            limit: config.max_artifact_bytes,
            actual: expected_len,
        });
    }

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&part_path)
        .map_err(|err| UpdateError::Io {
            reason: format!("failed to create staging file: {err}"),
        })?;

    let mut sha256_ctx = DigestContext::new(&SHA256);
    let mut blake2b = Blake2b512::new();
    let mut total_bytes: u64 = 0;

    while let Some(chunk) = response.chunk().await.map_err(|err| UpdateError::Http {
        reason: err.to_string(),
    })? {
        total_bytes = total_bytes.saturating_add(chunk.len() as u64);
        if total_bytes > config.max_artifact_bytes {
            return Err(UpdateError::PayloadTooLarge {
                limit: config.max_artifact_bytes,
                actual: total_bytes,
            });
        }
        file.write_all(&chunk).map_err(|err| UpdateError::Io {
            reason: format!("failed writing staged artifact: {err}"),
        })?;
        sha256_ctx.update(&chunk);
        if sig.algorithm == MinisignAlgorithm::PrehashedBlake2b512 {
            blake2b.update(&chunk);
        }
    }

    file.flush()
        .and_then(|_| file.sync_all())
        .map_err(|err| UpdateError::Io {
            reason: format!("failed syncing staged artifact: {err}"),
        })?;
    drop(file);

    let actual_sha256 = encode_lower_hex(sha256_ctx.finish().as_ref());
    if let Some(expected_sha256) = info.sha256.as_deref()
        && actual_sha256 != expected_sha256
    {
        return Err(UpdateError::HashMismatch {
            expected: expected_sha256.to_string(),
            actual: actual_sha256,
        });
    }

    let verified = match sig.algorithm {
        MinisignAlgorithm::PrehashedBlake2b512 => {
            let blake2b_digest = blake2b.finalize();
            sig.verify_prehashed(&pubkey, &blake2b_digest)?
        }
        MinisignAlgorithm::LegacyRawEd25519 => {
            let full_bytes = fs::read(&part_path).map_err(|err| UpdateError::Io {
                reason: format!("failed reading staged artifact for legacy verification: {err}"),
            })?;
            sig.verify_bytes(&pubkey, &full_bytes)?
        }
    };

    if verified.signed_version.as_deref() != Some(bound_version) {
        return Err(UpdateError::SignedVersionMismatch {
            expected: bound_version.to_string(),
            signed: verified.signed_version,
        });
    }

    let final_name = staged_filename(&info.target, &info.version);
    let final_path = stage_guard.path().join(final_name);
    fs::rename(&part_path, &final_path).map_err(|err| UpdateError::Io {
        reason: format!("failed finalizing staged artifact: {err}"),
    })?;
    let stage_directory = stage_guard.disarm();

    Ok(UpdateStageOutcome {
        info: info.clone(),
        stage_directory,
        artifact_path: final_path,
        sha256: actual_sha256,
        byte_len: total_bytes,
        trusted_comment: verified.trusted_comment,
    })
}

/// Builds the exact command-line arguments passed to `codenomad-rune-setup.exe`.
pub fn build_installer_args(options: &InstallLaunchOptions) -> Result<Vec<OsString>, UpdateError> {
    let mut args = vec![OsString::from("--silent")];
    if options.relaunch_after_install {
        args.push(OsString::from("--launch"));
    }
    if let Some(root) = options.install_root.as_deref() {
        validate_plain_absolute_path(root, "install_root")?;
        args.push(OsString::from("--dir"));
        args.push(root.as_os_str().to_os_string());
    }
    if let Some(log_path) = options.log_path.as_deref() {
        validate_plain_absolute_path(log_path, "log_path")?;
        args.push(OsString::from("--log"));
        args.push(log_path.as_os_str().to_os_string());
    }
    Ok(args)
}

/// Validated, pre-staged platform install handoff produced by [`prepare_install`] BEFORE
/// closing the application window or stopping `codenomad-rs`.
///
/// Dropping a `PreparedInstall` without calling [`execute_prepared_install`] cleans up any
/// intermediate files created during preparation (such as a pre-extracted macOS `.app` or
/// pre-copied Linux sibling AppImage).
#[derive(Debug)]
pub struct PreparedInstall {
    stage_directory: PathBuf,
    plan: PreparedInstallPlan,
    relaunch_env: Vec<(OsString, OsString)>,
    relaunch_env_remove: Vec<OsString>,
    executed: bool,
}

#[derive(Debug)]
enum PreparedInstallPlan {
    #[cfg(target_os = "windows")]
    Windows {
        artifact_path: PathBuf,
        args: Vec<OsString>,
    },
    #[cfg(target_os = "macos")]
    Macos {
        extract_dir: PathBuf,
        extracted_app: PathBuf,
        target_app: PathBuf,
        final_app: PathBuf,
        relaunch: bool,
    },
    #[cfg(target_os = "linux")]
    Linux {
        temp_sibling: PathBuf,
        target_appimage: PathBuf,
        relaunch: bool,
    },
}

impl PreparedInstall {
    /// Staging directory holding the verified update artifact.
    pub fn stage_directory(&self) -> &Path {
        &self.stage_directory
    }
}

impl Drop for PreparedInstall {
    fn drop(&mut self) {
        if !self.executed {
            #[cfg(target_os = "macos")]
            {
                let PreparedInstallPlan::Macos { extract_dir, .. } = &self.plan;
                let _ = fs::remove_dir_all(extract_dir);
            }
            #[cfg(target_os = "linux")]
            {
                let PreparedInstallPlan::Linux { temp_sibling, .. } = &self.plan;
                let _ = fs::remove_file(temp_sibling);
            }
        }
    }
}

fn validate_env_key(key: &std::ffi::OsStr, field: &str) -> Result<(), UpdateError> {
    let Some(text) = key.to_str() else {
        return Err(UpdateError::InvalidInstallOption {
            reason: format!("{field} name must be valid UTF-8"),
        });
    };
    if text.is_empty() || text.contains('=') || text.contains('\0') {
        return Err(UpdateError::InvalidInstallOption {
            reason: format!("{field} name is invalid: {text:?}"),
        });
    }
    Ok(())
}

fn validate_relaunch_env(options: &InstallLaunchOptions) -> Result<(), UpdateError> {
    for (key, value) in &options.relaunch_env {
        validate_env_key(key, "relaunch_env")?;
        if value.as_encoded_bytes().contains(&b'\0') {
            return Err(UpdateError::InvalidInstallOption {
                reason: "relaunch_env value must not contain NUL bytes".into(),
            });
        }
    }
    for key in &options.relaunch_env_remove {
        validate_env_key(key, "relaunch_env_remove")?;
    }
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn build_macos_open_args(
    target_app: &Path,
    relaunch_env: &[(OsString, OsString)],
) -> Vec<OsString> {
    let mut args = vec![OsString::from("-n")];
    for (key, value) in relaunch_env {
        let mut entry = key.clone();
        entry.push("=");
        entry.push(value);
        args.push(OsString::from("--env"));
        args.push(entry);
    }
    args.push(target_app.as_os_str().to_os_string());
    args
}

#[cfg(target_os = "windows")]
pub(crate) fn build_windows_installer_command(
    artifact_path: &Path,
    stage_directory: &Path,
    args: &[OsString],
    relaunch_env: &[(OsString, OsString)],
    relaunch_env_remove: &[OsString],
) -> std::process::Command {
    use std::os::windows::process::CommandExt as _;
    use std::process::{Command, Stdio};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const DETACHED_PROCESS: u32 = 0x0000_0008;

    let mut command = Command::new(artifact_path);
    // Run from the staging folder so the detached installer never inherits an open
    // directory handle on `install_root`, which would block atomic folder swap on Windows.
    command
        .current_dir(stage_directory)
        .args(args)
        .env_remove("__COMPAT_LAYER")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS);
    for key in relaunch_env_remove {
        command.env_remove(key);
    }
    for (key, value) in relaunch_env {
        command.env(key, value);
    }
    command
}

/// Validates and performs every fallible pre-shutdown install step while the application and
/// its embedded backend are still running:
/// - Windows: verifies the staged `.exe`, resolves `install_root`, validates installer flags.
/// - macOS: validates `.app.tar.gz`, locates the target `.app`, extracts and verifies the bundle.
/// - Linux: validates `.AppImage` and `APPIMAGE`, copies + fsyncs + `chmod 0o755` into a sibling
///   temp file on the same filesystem.
pub fn prepare_install(
    staged: &UpdateStageOutcome,
    options: &InstallLaunchOptions,
) -> Result<PreparedInstall, UpdateError> {
    validate_relaunch_env(options)?;
    let meta = fs::symlink_metadata(&staged.artifact_path).map_err(|err| UpdateError::Io {
        reason: format!("staged artifact is unavailable: {err}"),
    })?;
    if !meta.file_type().is_file() {
        return Err(UpdateError::InvalidInstallOption {
            reason: "staged artifact must be a regular file".into(),
        });
    }

    #[cfg(target_os = "windows")]
    {
        let is_exe = staged
            .artifact_path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"));
        if !is_exe {
            return Err(UpdateError::InvalidInstallOption {
                reason: "Windows installer artifact must have .exe extension".into(),
            });
        }

        let mut resolved = options.clone();
        if resolved.install_root.is_none() {
            let product = codenomad_windows_install::Product::release(&resolved.current_version);
            resolved.install_root = codenomad_windows_install::installed_root(&product);
        }
        if resolved.install_root.is_none() {
            return Err(UpdateError::InvalidInstallOption {
                reason:
                    "no registered Windows installation root found; pass install_root explicitly"
                        .into(),
            });
        }
        let args = build_installer_args(&resolved)?;
        Ok(PreparedInstall {
            stage_directory: staged.stage_directory.clone(),
            plan: PreparedInstallPlan::Windows {
                artifact_path: staged.artifact_path.clone(),
                args,
            },
            relaunch_env: options.relaunch_env.clone(),
            relaunch_env_remove: options.relaunch_env_remove.clone(),
            executed: false,
        })
    }

    #[cfg(target_os = "macos")]
    {
        let is_app_tar_gz = staged
            .artifact_path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.to_ascii_lowercase().ends_with(".app.tar.gz"));
        if !is_app_tar_gz {
            return Err(UpdateError::InvalidInstallOption {
                reason: "macOS updater artifact must have .app.tar.gz extension".into(),
            });
        }
        let target_app = match options.install_root.clone() {
            Some(explicit) => explicit,
            None => {
                let current_exe = std::env::current_exe().map_err(|err| UpdateError::Io {
                    reason: format!("failed to locate current executable: {err}"),
                })?;
                super::archive::macos_app_bundle_from_exe(&current_exe).ok_or_else(|| {
                    UpdateError::InvalidInstallOption {
                        reason: "running executable is not inside a .app bundle".into(),
                    }
                })?
            }
        };
        validate_plain_absolute_path(&target_app, "install_root")?;
        if !target_app
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.len() > 4 && name.ends_with(".app"))
        {
            return Err(UpdateError::InvalidInstallOption {
                reason: "macOS install target must be a .app bundle directory".into(),
            });
        }

        let extract_dir = staged.stage_directory.join("extracted");
        let extracted_app = super::archive::extract_macos_app_bundle(
            &staged.artifact_path,
            &extract_dir,
            super::archive::DEFAULT_MAX_UNPACKED_BYTES,
        )?;
        if let Err(error) = validate_macos_install_bundle(&extracted_app) {
            let _ = fs::remove_dir_all(&extract_dir);
            return Err(error);
        }
        let final_app = if target_app.file_name().and_then(|n| n.to_str())
            == Some("CodeNomad Rune.app")
            && extracted_app.file_name().and_then(|n| n.to_str()) == Some("CodeNomad.app")
        {
            target_app
                .parent()
                .map(|parent| parent.join("CodeNomad.app"))
                .unwrap_or_else(|| target_app.clone())
        } else {
            target_app.clone()
        };
        Ok(PreparedInstall {
            stage_directory: staged.stage_directory.clone(),
            plan: PreparedInstallPlan::Macos {
                extract_dir,
                extracted_app,
                target_app,
                final_app,
                relaunch: options.relaunch_after_install,
            },
            relaunch_env: options.relaunch_env.clone(),
            relaunch_env_remove: options.relaunch_env_remove.clone(),
            executed: false,
        })
    }

    #[cfg(target_os = "linux")]
    {
        let is_appimage = staged
            .artifact_path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("AppImage"));
        if !is_appimage {
            return Err(UpdateError::InvalidInstallOption {
                reason: "Linux updater artifact must have .AppImage extension".into(),
            });
        }
        let target_appimage = match &options.install_root {
            Some(explicit) => super::archive::validate_linux_appimage_target(explicit)?,
            None => current_appimage().ok_or_else(|| UpdateError::InvalidInstallOption {
                reason: "running executable does not belong to a valid AppImage".into(),
            })?,
        };
        let temp_sibling = super::archive::stage_file_replacement_sibling(
            &staged.artifact_path,
            &target_appimage,
        )?;
        Ok(PreparedInstall {
            stage_directory: staged.stage_directory.clone(),
            plan: PreparedInstallPlan::Linux {
                temp_sibling,
                target_appimage,
                relaunch: options.relaunch_after_install,
            },
            relaunch_env: options.relaunch_env.clone(),
            relaunch_env_remove: options.relaunch_env_remove.clone(),
            executed: false,
        })
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = build_installer_args(options)?;
        Err(UpdateError::UnsupportedPlatform {
            detail: format!(
                "installer handoff is not supported on {}",
                std::env::consts::OS
            ),
        })
    }
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn validate_macos_install_bundle(app: &Path) -> Result<(), UpdateError> {
    let valid_file = |path: &str, _required_mode: u32| {
        fs::symlink_metadata(app.join(path)).is_ok_and(|meta| {
            #[cfg(unix)]
            if std::os::unix::fs::MetadataExt::mode(&meta) & _required_mode != _required_mode {
                return false;
            }
            meta.is_file() && meta.len() > 0
        })
    };
    for (path, required_mode) in [
        ("Contents/Info.plist", 0o400),
        ("Contents/MacOS/codenomad-rs", 0o500),
    ] {
        if !valid_file(path, required_mode) {
            return Err(UpdateError::InvalidInstallOption {
                reason: format!("missing or invalid macOS bundle file: {path}"),
            });
        }
    }
    if !valid_file("Contents/MacOS/codenomad", 0o500)
        && !valid_file("Contents/MacOS/codenomad-rune", 0o500)
    {
        return Err(UpdateError::InvalidInstallOption {
            reason: "missing or invalid macOS bundle file: Contents/MacOS/codenomad".into(),
        });
    }
    Ok(())
}

/// Executes the minimal post-shutdown install handoff prepared by [`prepare_install`].
///
/// On macOS and Linux, removes `stage_directory` once the replacement completes.
/// On Windows, keeps `stage_directory` alive for the detached `codenomad-rune-setup.exe`.
pub fn execute_prepared_install(mut prepared: PreparedInstall) -> Result<(), UpdateError> {
    prepared.executed = true;

    #[cfg(target_os = "windows")]
    {
        let PreparedInstallPlan::Windows {
            artifact_path,
            args,
        } = &prepared.plan;

        let mut command = build_windows_installer_command(
            artifact_path,
            &prepared.stage_directory,
            args,
            &prepared.relaunch_env,
            &prepared.relaunch_env_remove,
        );

        command.spawn().map_err(|err| UpdateError::Io {
            reason: format!("failed to launch staged installer: {err}"),
        })?;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    {
        use std::process::{Command, Stdio};

        let PreparedInstallPlan::Macos {
            extracted_app,
            target_app,
            final_app,
            relaunch,
            ..
        } = &prepared.plan;

        let swap = super::archive::swap_or_rename_directory_atomically(
            extracted_app,
            target_app,
            final_app,
        );
        let _ = fs::remove_dir_all(&prepared.stage_directory);
        let launched_app = swap?;

        if *relaunch {
            let args = build_macos_open_args(&launched_app, &prepared.relaunch_env);
            Command::new("/usr/bin/open")
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|err| UpdateError::Io {
                    reason: format!("failed to relaunch updated macOS bundle: {err}"),
                })?;
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    {
        use std::process::{Command, Stdio};

        let PreparedInstallPlan::Linux {
            temp_sibling,
            target_appimage,
            relaunch,
        } = &prepared.plan;

        let commit = super::archive::commit_file_replacement(temp_sibling, target_appimage);
        let _ = fs::remove_dir_all(&prepared.stage_directory);
        commit?;

        if *relaunch {
            let mut command = Command::new(target_appimage);
            if let Some(parent) = target_appimage.parent() {
                command.current_dir(parent);
            }
            command
                .env_remove("APPIMAGE")
                .env_remove("APPDIR")
                .env_remove("ARGV0")
                .env_remove("OWD")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            for key in &prepared.relaunch_env_remove {
                command.env_remove(key);
            }
            for (key, value) in &prepared.relaunch_env {
                command.env(key, value);
            }
            command.spawn().map_err(|err| UpdateError::Io {
                reason: format!("failed to relaunch updated AppImage: {err}"),
            })?;
        }
        Ok(())
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        match prepared.plan {}
    }
}

/// Launches the verified staged installer or performs the atomic macOS/Linux bundle swap.
pub fn launch_installer(
    staged: &UpdateStageOutcome,
    options: &InstallLaunchOptions,
) -> Result<(), UpdateError> {
    let prepared = prepare_install(staged, options)?;
    execute_prepared_install(prepared)
}

pub(crate) fn build_http_client(
    allow_loopback_http: bool,
    current_version: &str,
) -> Result<reqwest::Client, UpdateError> {
    let policy = reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= MAX_REDIRECTS {
            return attempt.error("too many HTTP redirects");
        }
        match validate_update_url(attempt.url().as_str(), allow_loopback_http) {
            Ok(_) => attempt.follow(),
            Err(err) => attempt.error(err.to_string()),
        }
    });
    let user_agent = format!("CodeNomad-Rune-Updater/{}", current_version.trim());
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(READ_TIMEOUT)
        .redirect(policy)
        .user_agent(user_agent)
        .build()
        .map_err(|err| UpdateError::Http {
            reason: format!("failed to construct HTTP client: {err}"),
        })
}

pub(crate) fn validate_plain_absolute_path(path: &Path, field: &str) -> Result<(), UpdateError> {
    if !path.is_absolute() {
        return Err(UpdateError::InvalidInstallOption {
            reason: format!("{field} must be an absolute path"),
        });
    }
    #[cfg(target_os = "windows")]
    {
        use std::path::Prefix;
        let is_plain_prefix = matches!(
            path.components().next(),
            Some(Component::Prefix(prefix))
                if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::UNC(..))
        );
        if !is_plain_prefix {
            return Err(UpdateError::InvalidInstallOption {
                reason: format!("{field} must use a plain drive or UNC prefix"),
            });
        }
    }
    if path
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(UpdateError::InvalidInstallOption {
            reason: format!("{field} must not contain '..' segments"),
        });
    }
    Ok(())
}

fn staged_filename(target: &str, version: &str) -> String {
    let safe_version: String = version
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '.' || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let ext = match target {
        "windows-x86_64-rune" => ".exe",
        "darwin-aarch64-rune" | "darwin-x86_64-rune" => ".app.tar.gz",
        "linux-x86_64-rune" | "linux-aarch64-rune" => ".AppImage",
        _ => ".bin",
    };
    format!("codenomad-rune-update-{safe_version}{ext}")
}

/// Owns a unique staging subdirectory and deletes it automatically on any error path.
struct StageDirGuard {
    directory: PathBuf,
    armed: bool,
}

impl StageDirGuard {
    fn create_under(staging_root: &Path) -> Result<Self, UpdateError> {
        validate_plain_absolute_path(staging_root, "staging_root")?;
        if let Ok(meta) = fs::symlink_metadata(staging_root) {
            if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                return Err(UpdateError::Io {
                    reason: "staging root must be a real directory, not a symlink or file".into(),
                });
            }
        } else {
            fs::create_dir_all(staging_root).map_err(|err| UpdateError::Io {
                reason: format!("failed to create staging root: {err}"),
            })?;
        }
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let seq = STAGE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let directory = staging_root.join(format!("stage-{}-{seq}-{nanos}", std::process::id()));
        fs::create_dir(&directory).map_err(|err| UpdateError::Io {
            reason: format!("failed to create unique staging directory: {err}"),
        })?;
        Ok(Self {
            directory,
            armed: true,
        })
    }

    fn path(&self) -> &Path {
        &self.directory
    }

    fn disarm(mut self) -> PathBuf {
        self.armed = false;
        self.directory.clone()
    }
}

impl Drop for StageDirGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }
}
