#[cfg(target_os = "macos")]
use std::fs;
use std::path::{Path, PathBuf};

use codenomad_client::speech::sha256_bytes_hex;
use codenomad_host_process::file_stamp::file_stamp;
use serde_json::{Value, json};

use super::super::manifest::{
    ArtifactSpec, HEX_VERSION, PARAKEET_MODEL, SILERO_VAD, current_platform_tag,
    discover_installation, receipt_matches,
};
use super::{HexCapabilitiesState, HexComponent, HexPlan, HexPlanPart};

pub(super) struct PartInspection {
    pub(super) component: HexComponent,
    pub(super) spec: ArtifactSpec,
    pub(super) path: PathBuf,
    pub(super) partial: PathBuf,
    pub(super) ready: bool,
    pub(super) stamp: Option<String>,
    pub(super) file_stamp: Option<String>,
    pub(super) retained_stamp: Option<String>,
    pub(super) offset: u64,
    pub(super) download_bytes: u64,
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

pub(super) fn partial_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".part");
    PathBuf::from(name)
}

pub(super) fn receipt_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".verified.json");
    PathBuf::from(name)
}

#[cfg(target_os = "macos")]
pub(super) fn mac_app_stamp(app: &Path) -> Option<String> {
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
pub(super) fn mac_verified_stamp(engine_dir: &Path) -> Option<String> {
    let stamp = mac_app_stamp(&engine_dir.join("Hex.app"))?;
    let bytes = fs::read(engine_dir.join("mac-app.verified.json")).ok()?;
    let receipt: Value = serde_json::from_slice(&bytes).ok()?;
    (receipt.get("stamp").and_then(Value::as_str) == Some(stamp.as_str())).then_some(stamp)
}

pub(super) fn inspect_parts(
    root: &Path,
) -> Option<(PathBuf, PathBuf, ArtifactSpec, Vec<PartInspection>)> {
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
        } else if offset >= spec.bytes {
            // prepare_existing_parts discards full-size partials before downloading.
            spec.bytes
        } else {
            spec.bytes - offset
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

pub(super) fn plan_id_for_parts(parts: &[PartInspection]) -> String {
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
