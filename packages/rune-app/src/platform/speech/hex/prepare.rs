//! Hex local installation inspection and non-blocking background preparation (download, resume,
//! SHA-256 verification, receipt publishing), matching `packages/desktop-speech/hex-cache.mjs`.
use std::{
    fs::{self, OpenOptions},
    io::Write,
    net::TcpListener,
    path::{Path, PathBuf},
};

use codenomad_client::{Receiver, Sender, Wake, speech::sha256_bytes_hex};
use codenomad_host_process::file_stamp::file_stamp;
use serde_json::{Value, json};

use super::manifest::{
    ArtifactSpec, HEX_VERSION, PARAKEET_MODEL, SILERO_VAD, compute_plan_id, current_platform_tag,
    discover_installation, partial_stamp, receipt_matches,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HexComponent {
    Engine,
    Model,
    Vad,
}

impl HexComponent {
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Engine => "settings.speech.device.component.engine",
            Self::Model => "settings.speech.device.component.model",
            Self::Vad => "settings.speech.device.component.vad",
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Engine => "engine",
            Self::Model => "model",
            Self::Vad => "vad",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HexPlanPart {
    pub component: HexComponent,
    pub download_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HexPlan {
    pub id: String,
    pub missing: Vec<HexPlanPart>,
}

impl HexPlan {
    pub fn total_bytes(&self) -> u64 {
        self.missing.iter().map(|p| p.download_bytes).sum()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HexCapabilitiesState {
    Ready,
    NeedsPreparation(HexPlan),
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HexPreparePhase {
    Starting,
    Downloading {
        downloaded_bytes: u64,
        total_bytes: u64,
    },
    Verifying,
    Stopping,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HexPrepareError {
    PlanChanged,
    Busy,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HexPrepareEvent {
    Phase(HexPreparePhase),
    Prepared,
    Cancelled,
    Error(HexPrepareError),
}

struct PartInspection {
    component: HexComponent,
    spec: ArtifactSpec,
    path: PathBuf,
    partial: PathBuf,
    ready: bool,
    stamp: Option<String>,
    file_stamp: Option<String>,
    retained_stamp: Option<String>,
    offset: u64,
    download_bytes: u64,
}

fn part_path_for(
    version_dir: &Path,
    engine_dir: &Path,
    component: HexComponent,
    spec: ArtifactSpec,
) -> PathBuf {
    match component {
        HexComponent::Engine => engine_dir.join(spec.filename),
        HexComponent::Model | HexComponent::Vad => version_dir.join("models").join(spec.filename),
    }
}

fn partial_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".part");
    PathBuf::from(name)
}

fn receipt_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".verified.json");
    PathBuf::from(name)
}

#[cfg(target_os = "macos")]
const MAC_CODESIGN_REQUIREMENT: &str = r#"anchor apple generic and identifier "anomaly.hex" and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = "5NZ4Q7NXJ4""#;

#[cfg(target_os = "macos")]
fn mac_app_stamp(app: &Path) -> Option<String> {
    let contents = app.join("Contents");
    let macos = contents.join("MacOS");
    for dir in [app, &contents, &macos] {
        let meta = fs::symlink_metadata(dir).ok()?;
        if !meta.file_type().is_dir() || meta.file_type().is_symlink() {
            return None;
        }
    }
    let exe_stamp = file_stamp(&macos.join("hex")).ok()?;
    let plist_stamp = file_stamp(&contents.join("Info.plist")).ok()?;
    Some(format!(
        "{}/{}",
        exe_stamp.node_stamp(),
        plist_stamp.node_stamp()
    ))
}

#[cfg(target_os = "macos")]
fn mac_verified_stamp(engine_dir: &Path) -> Option<String> {
    let stamp = mac_app_stamp(&engine_dir.join("Hex.app"))?;
    let bytes = fs::read(engine_dir.join("mac-app.verified.json")).ok()?;
    let receipt: Value = serde_json::from_slice(&bytes).ok()?;
    (receipt.get("stamp").and_then(Value::as_str) == Some(stamp.as_str())).then_some(stamp)
}

fn inspect_parts(root: &Path) -> Option<(PathBuf, PathBuf, ArtifactSpec, Vec<PartInspection>)> {
    let (os_tag, arch_tag, engine_spec) = current_platform_tag()?;
    let version_dir = root.join(format!("hex-{HEX_VERSION}"));
    let engine_dir = version_dir.join(format!("{os_tag}-{arch_tag}"));
    let specs = [
        (HexComponent::Engine, engine_spec),
        (HexComponent::Model, PARAKEET_MODEL),
        (HexComponent::Vad, SILERO_VAD),
    ];
    let mut parts = Vec::with_capacity(3);
    for (component, spec) in specs {
        let path = part_path_for(&version_dir, &engine_dir, component, spec);
        let partial = partial_path(&path);
        let retained_meta = file_stamp(&partial).ok();
        let retained_stamp = retained_meta.as_ref().map(|s| s.node_stamp());
        let offset = retained_meta
            .as_ref()
            .filter(|s| s.len() <= spec.bytes)
            .map_or(0, |s| s.len());
        let file_meta = file_stamp(&path).ok();
        let file_stamp_str = file_meta.as_ref().map(|s| s.node_stamp());
        #[cfg(target_os = "macos")]
        let (ready, stamp) = if component == HexComponent::Engine {
            let mac_stamp = mac_verified_stamp(&engine_dir);
            (
                mac_stamp.is_some(),
                mac_stamp.or_else(|| file_stamp_str.clone()),
            )
        } else {
            let verified = receipt_matches(&path, spec);
            (
                verified.is_some(),
                verified
                    .as_ref()
                    .map(|(_, s)| s.clone())
                    .or_else(|| file_stamp_str.clone()),
            )
        };
        #[cfg(not(target_os = "macos"))]
        let (ready, stamp) = {
            let verified = receipt_matches(&path, spec);
            (
                verified.is_some(),
                verified
                    .as_ref()
                    .map(|(_, s)| s.clone())
                    .or_else(|| file_stamp_str.clone()),
            )
        };
        let download_bytes = if ready || file_meta.is_some_and(|m| m.len() == spec.bytes) {
            0
        } else {
            spec.bytes.saturating_sub(offset)
        };
        parts.push(PartInspection {
            component,
            spec,
            path,
            partial,
            ready,
            stamp,
            file_stamp: file_stamp_str,
            retained_stamp,
            offset,
            download_bytes,
        });
    }
    Some((version_dir, engine_dir, engine_spec, parts))
}

fn plan_id_for_parts(parts: &[PartInspection]) -> String {
    let rows: Vec<Value> = parts
        .iter()
        .map(|p| {
            json!([
                p.component.as_str(),
                p.spec.url,
                p.spec.sha256,
                p.spec.bytes,
                p.ready,
                p.stamp,
                p.file_stamp,
                p.retained_stamp,
                Value::Null,
            ])
        })
        .collect();
    let encoded = serde_json::to_vec(&rows).unwrap_or_default();
    sha256_bytes_hex(&encoded)
}

pub fn inspect_capabilities(root: &Path) -> HexCapabilitiesState {
    if discover_installation(root).is_some() {
        return HexCapabilitiesState::Ready;
    }
    let Some((_, _, _, parts)) = inspect_parts(root) else {
        return HexCapabilitiesState::Unavailable;
    };
    let id = plan_id_for_parts(&parts);
    let mut missing: Vec<HexPlanPart> = parts
        .iter()
        .filter(|p| !p.ready)
        .map(|p| HexPlanPart {
            component: p.component,
            download_bytes: p.download_bytes,
        })
        .collect();
    if missing.is_empty() {
        missing.push(HexPlanPart {
            component: HexComponent::Engine,
            download_bytes: 0,
        });
    }
    HexCapabilitiesState::NeedsPreparation(HexPlan { id, missing })
}

pub(crate) fn allowed_artifact_url(url: &reqwest::Url, initial_host: &str) -> bool {
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    host == initial_host
        || (initial_host == "huggingface.co"
            && (host.ends_with(".hf.co") || host.ends_with(".huggingface.co")))
}

/// Strips Windows verbatim prefixes (`\\?\` and `\\?\UNC\`) before lowercasing so the
/// cache lock port matches Node's `realpathSync(root).toLowerCase()` across Electron/Tauri/Rune.
pub(crate) fn normalize_lock_spelling(raw: &str, is_windows: bool) -> String {
    if !is_windows {
        return raw.to_owned();
    }
    let stripped = if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        raw.to_owned()
    };
    stripped.to_ascii_lowercase()
}

fn acquire_cache_lock(root: &Path) -> Result<TcpListener, HexPrepareError> {
    fs::create_dir_all(root).map_err(|_| HexPrepareError::Failed)?;
    let canonical = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let spelling = normalize_lock_spelling(&canonical.to_string_lossy(), cfg!(windows));
    let digest = sha256_bytes_hex(spelling.as_bytes());
    let prefix = u16::from_str_radix(&digest[..4], 16).unwrap_or(0);
    let port = 16_384 + (prefix % 16_384);
    TcpListener::bind(("127.0.0.1", port)).map_err(|err| {
        if err.kind() == std::io::ErrorKind::AddrInUse {
            HexPrepareError::Busy
        } else {
            HexPrepareError::Failed
        }
    })
}

fn publish_atomic(path: &Path, content: &[u8]) -> std::io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
    fs::create_dir_all(parent)?;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let tmp = parent.join(format!(".tmp-{}-{nonce:x}", std::process::id()));
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&tmp)?;
    file.write_all(content)?;
    file.sync_all()?;
    drop(file);
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

fn write_verified_receipt(path: &Path, spec: ArtifactSpec) -> Result<String, HexPrepareError> {
    let stamp = file_stamp(path).map_err(|_| HexPrepareError::Failed)?;
    if stamp.len() != spec.bytes {
        return Err(HexPrepareError::Failed);
    }
    let stamp_str = stamp.node_stamp();
    let payload = json!({
        "bytes": spec.bytes,
        "sha256": spec.sha256,
        "stamp": stamp_str,
    });
    let bytes = serde_json::to_vec(&payload).map_err(|_| HexPrepareError::Failed)?;
    publish_atomic(&receipt_path(path), &bytes).map_err(|_| HexPrepareError::Failed)?;
    Ok(stamp_str)
}

fn is_cancelled(cancel: &Receiver<()>) -> bool {
    super::super::is_shutting_down() || cancel.is_closed() || !cancel.is_empty()
}

async fn download_artifact(
    client: &reqwest::Client,
    spec: ArtifactSpec,
    partial: &Path,
    offset: u64,
    base_downloaded: u64,
    total_bytes: u64,
    cancel: &Receiver<()>,
    events: &Sender<HexPrepareEvent>,
    wake: &Wake,
) -> Result<(), HexPrepareError> {
    let initial = reqwest::Url::parse(spec.url).map_err(|_| HexPrepareError::Failed)?;
    let initial_host = initial
        .host_str()
        .ok_or(HexPrepareError::Failed)?
        .to_owned();
    let mut url = initial;
    let mut response = None;
    for _ in 0..=4 {
        if is_cancelled(cancel) {
            return Err(HexPrepareError::Failed);
        }
        if !allowed_artifact_url(&url, &initial_host) {
            return Err(HexPrepareError::Failed);
        }
        let mut req = client
            .get(url.clone())
            .header(reqwest::header::ACCEPT_ENCODING, "identity");
        if offset > 0 {
            req = req.header(reqwest::header::RANGE, format!("bytes={offset}-"));
        }
        let Some(res) = super::super::cancellable_or_shutdown(cancel, req.send()).await else {
            return Err(HexPrepareError::Failed);
        };
        let resp = res.map_err(|_| HexPrepareError::Failed)?;
        if matches!(resp.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
            let Some(loc) = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
            else {
                return Err(HexPrepareError::Failed);
            };
            url = url.join(loc).map_err(|_| HexPrepareError::Failed)?;
            continue;
        }
        response = Some(resp);
        break;
    }
    let resp = response.ok_or(HexPrepareError::Failed)?;
    let expected = spec.bytes.saturating_sub(offset);
    if offset > 0 {
        let range_ok = resp.status() == reqwest::StatusCode::PARTIAL_CONTENT
            && resp
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                == Some(format!("bytes {offset}-{}/{}", spec.bytes - 1, spec.bytes).as_str());
        if !range_ok {
            return Err(HexPrepareError::PlanChanged);
        }
    } else if resp.status() != reqwest::StatusCode::OK {
        return Err(HexPrepareError::Failed);
    }
    if let Some(len) = resp
        .headers()
        .get(reqwest::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        && len != expected.to_string()
    {
        return Err(HexPrepareError::Failed);
    }

    let mut file = {
        let mut opts = OpenOptions::new();
        opts.write(true);
        if offset > 0 {
            opts.append(true);
        } else {
            let _ = fs::remove_file(partial);
            opts.create_new(true);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        opts.open(partial).map_err(|_| HexPrepareError::Failed)?
    };
    if file.metadata().map(|m| m.len()).unwrap_or(u64::MAX) != offset {
        return Err(HexPrepareError::PlanChanged);
    }

    let mut resp = resp;
    let mut received = 0u64;
    let mut last_notified = 0u64;
    while let Some(next_chunk) = super::super::cancellable_or_shutdown(cancel, resp.chunk()).await {
        let Some(chunk) = next_chunk.map_err(|_| HexPrepareError::Failed)? else {
            break;
        };
        let chunk_len = chunk.len() as u64;
        if received.saturating_add(chunk_len) > expected {
            return Err(HexPrepareError::Failed);
        }
        file.write_all(&chunk)
            .map_err(|_| HexPrepareError::Failed)?;
        received += chunk_len;
        if received.saturating_sub(last_notified) >= 256 * 1024 || received == expected {
            last_notified = received;
            let _ = events.try_send(HexPrepareEvent::Phase(HexPreparePhase::Downloading {
                downloaded_bytes: base_downloaded.saturating_add(received),
                total_bytes,
            }));
            wake();
        }
    }
    if is_cancelled(cancel) {
        return Err(HexPrepareError::Failed);
    }
    if received != expected {
        return Err(HexPrepareError::Failed);
    }
    file.sync_all().map_err(|_| HexPrepareError::Failed)?;
    Ok(())
}

pub async fn prepare(
    root: PathBuf,
    expected_plan_id: String,
    cancel: Receiver<()>,
    events: Sender<HexPrepareEvent>,
    wake: Wake,
) {
    let _ = events.try_send(HexPrepareEvent::Phase(HexPreparePhase::Starting));
    wake();
    if is_cancelled(&cancel) {
        let _ = events.send(HexPrepareEvent::Cancelled).await;
        wake();
        return;
    }

    let outcome = run_prepare(&root, &expected_plan_id, &cancel, &events, &wake).await;
    if is_cancelled(&cancel) {
        let _ = events.send(HexPrepareEvent::Cancelled).await;
        wake();
        return;
    }
    match outcome {
        Ok(()) => {
            super::super::invalidate_dictation_route_cache(Some(wake.clone()));
            let _ = events.send(HexPrepareEvent::Prepared).await;
            wake();
        }
        Err(err) => {
            let _ = events.send(HexPrepareEvent::Error(err)).await;
            wake();
        }
    }
}

async fn run_prepare(
    root: &Path,
    expected_plan_id: &str,
    cancel: &Receiver<()>,
    events: &Sender<HexPrepareEvent>,
    wake: &Wake,
) -> Result<(), HexPrepareError> {
    let _lock = acquire_cache_lock(root)?;
    let (version_dir, engine_dir, engine_spec, parts) =
        inspect_parts(root).ok_or(HexPrepareError::Failed)?;
    let current_id = plan_id_for_parts(&parts);
    if current_id != expected_plan_id {
        return Err(HexPrepareError::PlanChanged);
    }
    super::stop_service();
    fs::create_dir_all(&engine_dir).map_err(|_| HexPrepareError::Failed)?;
    fs::create_dir_all(version_dir.join("models")).map_err(|_| HexPrepareError::Failed)?;

    let mut total_bytes: u64 = parts
        .iter()
        .filter(|p| !p.ready)
        .map(|p| p.download_bytes)
        .sum();
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| HexPrepareError::Failed)?;

    let mut downloaded = 0u64;
    for part in &parts {
        if is_cancelled(cancel) {
            return Err(HexPrepareError::Failed);
        }
        if part.ready {
            continue;
        }
        // If complete file already sits on disk, verify SHA-256 directly without re-downloading.
        let already_present = file_stamp(&part.path)
            .ok()
            .is_some_and(|m| m.len() == part.spec.bytes);
        let mut redownload_corrupt = false;
        if already_present {
            let _ = events.try_send(HexPrepareEvent::Phase(HexPreparePhase::Verifying));
            wake();
            let path_clone = part.path.clone();
            let spec = part.spec;
            let Some(verified) = super::super::cancellable_or_shutdown(
                cancel,
                tokio::task::spawn_blocking(move || {
                    codenomad_client::speech::sha256_file_hex(&path_clone, spec.bytes)
                        .is_ok_and(|d| d == spec.sha256)
                }),
            )
            .await
            else {
                return Err(HexPrepareError::Failed);
            };
            if verified.unwrap_or(false) {
                seal_part(part, &engine_dir)?;
                continue;
            }
            let _ = fs::remove_file(&part.path);
            redownload_corrupt = true;
        }

        let offset = if part.offset < part.spec.bytes {
            part.offset
        } else {
            let _ = fs::remove_file(&part.partial);
            0
        };
        if redownload_corrupt && part.download_bytes == 0 {
            total_bytes = total_bytes.saturating_add(part.spec.bytes.saturating_sub(offset));
        }
        let _ = events.try_send(HexPrepareEvent::Phase(HexPreparePhase::Downloading {
            downloaded_bytes: downloaded,
            total_bytes,
        }));
        wake();
        if let Err(err) = download_artifact(
            &client,
            part.spec,
            &part.partial,
            offset,
            downloaded,
            total_bytes,
            cancel,
            events,
            wake,
        )
        .await
        {
            if err == HexPrepareError::PlanChanged && offset > 0 {
                let _ = fs::remove_file(&part.partial);
            }
            return Err(err);
        }
        downloaded = downloaded.saturating_add(part.spec.bytes.saturating_sub(offset));

        let _ = events.try_send(HexPrepareEvent::Phase(HexPreparePhase::Verifying));
        wake();
        let partial_clone = part.partial.clone();
        let spec = part.spec;
        let Some(verified) = super::super::cancellable_or_shutdown(
            cancel,
            tokio::task::spawn_blocking(move || {
                codenomad_client::speech::sha256_file_hex(&partial_clone, spec.bytes)
                    .is_ok_and(|d| d == spec.sha256)
            }),
        )
        .await
        else {
            return Err(HexPrepareError::Failed);
        };
        if !verified.unwrap_or(false) {
            let _ = fs::remove_file(&part.partial);
            return Err(HexPrepareError::PlanChanged);
        }
        if is_cancelled(cancel) {
            return Err(HexPrepareError::Failed);
        }
        fs::rename(&part.partial, &part.path).map_err(|_| HexPrepareError::Failed)?;
        seal_part(part, &engine_dir)?;
    }

    let _ = events.try_send(HexPrepareEvent::Phase(HexPreparePhase::Verifying));
    wake();
    super::stop_service();

    let engine_path = engine_dir.join(engine_spec.filename);
    let model_path = version_dir.join("models").join(PARAKEET_MODEL.filename);
    let vad_path = version_dir.join("models").join(SILERO_VAD.filename);
    let (_, model_stamp) =
        receipt_matches(&model_path, PARAKEET_MODEL).ok_or(HexPrepareError::Failed)?;
    let (_, vad_stamp) = receipt_matches(&vad_path, SILERO_VAD).ok_or(HexPrepareError::Failed)?;
    #[cfg(target_os = "macos")]
    let (engine_stamp, engine_file_stamp) = (
        mac_verified_stamp(&engine_dir).ok_or(HexPrepareError::Failed)?,
        file_stamp(&engine_path).ok().map(|s| s.node_stamp()),
    );
    #[cfg(not(target_os = "macos"))]
    let (engine_stamp, engine_file_stamp) = {
        let (_, stamp) =
            receipt_matches(&engine_path, engine_spec).ok_or(HexPrepareError::Failed)?;
        (stamp.clone(), Some(stamp))
    };
    let final_plan = compute_plan_id(
        engine_spec,
        &engine_stamp,
        engine_file_stamp.as_deref(),
        partial_stamp(&engine_path).as_deref(),
        &model_stamp,
        partial_stamp(&model_path).as_deref(),
        &vad_stamp,
        partial_stamp(&vad_path).as_deref(),
    );
    let ready_bytes =
        serde_json::to_vec(&json!({ "plan": final_plan })).map_err(|_| HexPrepareError::Failed)?;
    publish_atomic(&engine_dir.join("ready.json"), &ready_bytes)
        .map_err(|_| HexPrepareError::Failed)?;

    if discover_installation(root).is_none() {
        return Err(HexPrepareError::Failed);
    }
    Ok(())
}

fn seal_part(part: &PartInspection, _engine_dir: &Path) -> Result<(), HexPrepareError> {
    #[cfg(all(unix, not(target_os = "macos")))]
    if part.component == HexComponent::Engine {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&part.path, fs::Permissions::from_mode(0o700));
    }
    #[cfg(target_os = "macos")]
    if part.component == HexComponent::Engine {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let temp = _engine_dir.join(format!("extract-{}-{nonce:x}", std::process::id()));
        fs::create_dir_all(&temp).map_err(|_| HexPrepareError::Failed)?;
        let staged_app = temp.join("Hex.app");
        let final_app = _engine_dir.join("Hex.app");
        let outcome = (|| -> Result<(), HexPrepareError> {
            let extract = std::process::Command::new("/usr/bin/ditto")
                .args(["-x", "-k"])
                .arg(&part.path)
                .arg(&temp)
                .status()
                .map_err(|_| HexPrepareError::Failed)?;
            if !extract.success() {
                return Err(HexPrepareError::Failed);
            }
            if mac_app_stamp(&staged_app).is_none() {
                return Err(HexPrepareError::Failed);
            }
            let verify_sig = std::process::Command::new("/usr/bin/codesign")
                .args([
                    "--verify",
                    "--deep",
                    "--strict",
                    &format!("-R={MAC_CODESIGN_REQUIREMENT}"),
                ])
                .arg(&staged_app)
                .status()
                .map_err(|_| HexPrepareError::Failed)?;
            if !verify_sig.success() {
                return Err(HexPrepareError::Failed);
            }
            let ver_out = std::process::Command::new("/usr/libexec/PlistBuddy")
                .args(["-c", "Print :CFBundleShortVersionString"])
                .arg(staged_app.join("Contents").join("Info.plist"))
                .output()
                .map_err(|_| HexPrepareError::Failed)?;
            if !ver_out.status.success()
                || String::from_utf8_lossy(&ver_out.stdout).trim() != HEX_VERSION
            {
                return Err(HexPrepareError::Failed);
            }
            let _ = fs::remove_dir_all(&final_app);
            fs::rename(&staged_app, &final_app).map_err(|_| HexPrepareError::Failed)?;
            let final_stamp = mac_app_stamp(&final_app).ok_or(HexPrepareError::Failed)?;
            let receipt_bytes = serde_json::to_vec(&json!({ "stamp": final_stamp }))
                .map_err(|_| HexPrepareError::Failed)?;
            publish_atomic(&_engine_dir.join("mac-app.verified.json"), &receipt_bytes)
                .map_err(|_| HexPrepareError::Failed)?;
            Ok(())
        })();
        let _ = fs::remove_dir_all(&temp);
        outcome?;
        let _ = write_verified_receipt(&part.path, part.spec)?;
        let _ = fs::remove_file(&part.partial);
        return Ok(());
    }
    let _ = write_verified_receipt(&part.path, part.spec)?;
    let _ = fs::remove_file(&part.partial);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowed_artifact_url_enforces_https_and_exact_hosts() {
        let ok_hex = reqwest::Url::parse("https://anoma.ly/release/hex/files/abc/hex.exe").unwrap();
        assert!(allowed_artifact_url(&ok_hex, "anoma.ly"));

        let ok_hf = reqwest::Url::parse("https://cdn-lfs.hf.co/repos/model.gguf").unwrap();
        assert!(allowed_artifact_url(&ok_hf, "huggingface.co"));

        let bad_http = reqwest::Url::parse("http://anoma.ly/hex.exe").unwrap();
        assert!(!allowed_artifact_url(&bad_http, "anoma.ly"));

        let bad_host = reqwest::Url::parse("https://evil.example/hex.exe").unwrap();
        assert!(!allowed_artifact_url(&bad_host, "anoma.ly"));
        assert!(!allowed_artifact_url(&bad_host, "huggingface.co"));

        let bad_port = reqwest::Url::parse("https://anoma.ly:8443/hex.exe").unwrap();
        assert!(!allowed_artifact_url(&bad_port, "anoma.ly"));
    }

    #[test]
    fn windows_lock_spelling_strips_verbatim_prefix_matching_node_realpath() {
        assert_eq!(
            normalize_lock_spelling(r"\\?\C:\Users\Admin\AppData\Local\CodeNomad\hex", true),
            r"c:\users\admin\appdata\local\codenomad\hex"
        );
        assert_eq!(
            normalize_lock_spelling(r"\\?\UNC\Server\Share\Hex", true),
            r"\\server\share\hex"
        );
        assert_eq!(
            normalize_lock_spelling("/Users/Alice/Library/Caches/CodeNomad/hex", false),
            "/Users/Alice/Library/Caches/CodeNomad/hex"
        );
    }

    #[test]
    fn inspect_capabilities_reports_needs_preparation_with_partial_resume_offset() {
        let dir = std::env::temp_dir().join(format!(
            "rune-hex-inspect-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let state = inspect_capabilities(&dir);
        if current_platform_tag().is_some() {
            let HexCapabilitiesState::NeedsPreparation(plan) = state else {
                panic!("expected NeedsPreparation, got {state:?}");
            };
            assert_eq!(plan.missing.len(), 3);
            let initial_total = plan.total_bytes();
            assert!(initial_total > 700_000_000);

            // Simulate a 4096-byte partial VAD download and verify remaining bytes shrink.
            let models_dir = dir.join(format!("hex-{HEX_VERSION}")).join("models");
            fs::create_dir_all(&models_dir).unwrap();
            let vad_partial = partial_path(&models_dir.join(SILERO_VAD.filename));
            fs::write(&vad_partial, vec![0u8; 4096]).unwrap();

            let HexCapabilitiesState::NeedsPreparation(resumed) = inspect_capabilities(&dir) else {
                panic!("expected NeedsPreparation after partial write");
            };
            assert_eq!(resumed.total_bytes(), initial_total - 4096);
            assert_ne!(resumed.id, plan.id);
        } else {
            assert_eq!(state, HexCapabilitiesState::Unavailable);
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn is_cancelled_does_not_consume_pending_cancel_signal() {
        let (tx, rx) = codenomad_client::bounded(1);
        assert!(!is_cancelled(&rx));
        tx.try_send(()).unwrap();
        assert!(is_cancelled(&rx));
        assert!(is_cancelled(&rx));
        drop(tx);
        assert!(is_cancelled(&rx));
    }
}
