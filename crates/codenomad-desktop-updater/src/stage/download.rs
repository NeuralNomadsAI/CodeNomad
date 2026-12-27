use std::{
    fs::{self, OpenOptions},
    io::Write as _,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use ring::digest::{Context as DigestContext, SHA256};

use super::validate_plain_absolute_path;
use crate::{
    UpdateError, UpdateInfo, UpdateStageOutcome, UpdaterConfig,
    manifest::{compare_versions, is_rune_target, validate_update_url},
    minisign::{
        Blake2b512, MinisignAlgorithm, MinisignPublicKey, MinisignSignature, encode_lower_hex,
    },
    resolve_expected_version,
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const READ_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_REDIRECTS: usize = 5;

static STAGE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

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
    mut progress: impl FnMut() -> Result<(), UpdateError>,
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
        if !chunk.is_empty() {
            progress()?;
        }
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
