use std::{
    fs,
    path::{Path, PathBuf},
};

use codenomad_client::{Receiver, Sender, Wake};
use codenomad_host_process::file_stamp::file_stamp;
use serde_json::json;

use super::super::manifest::{
    PARAKEET_MODEL, SILERO_VAD, compute_plan_id, discover_installation, partial_stamp,
    receipt_matches,
};
use super::download::{VerifyOutcome, download_artifact, verify_file_cancellable};
#[cfg(target_os = "macos")]
use super::inspect::mac_verified_stamp;
use super::inspect::{PartInspection, inspect_parts, plan_id_for_parts};
use super::storage::{acquire_cache_lock, publish_atomic, seal_part};
use super::{HexPrepareError, HexPrepareEvent, HexPreparePhase, RunError, is_cancelled};

/// Pre-pass before emitting any `Downloading` event: verifies any exact-size existing files
/// on disk (sealing valid ones, removing corrupt ones), discards invalid full-size `.part`
/// files, and returns the exact remaining download byte total.
pub(super) async fn prepare_existing_parts(
    parts: &mut [PartInspection],
    engine_dir: &Path,
    cancel: &Receiver<()>,
    events: &Sender<HexPrepareEvent>,
    wake: &Wake,
    mut stop_service: impl FnMut(),
) -> Result<u64, RunError> {
    let mut stopped = false;
    let mut ensure_stopped = || {
        if !stopped {
            stop_service();
            stopped = true;
        }
    };
    for part in parts.iter_mut() {
        if is_cancelled(cancel) {
            return Err(RunError::Cancelled);
        }
        if part.ready {
            part.download_bytes = 0;
            continue;
        }
        let already_present = file_stamp(&part.path)
            .ok()
            .is_some_and(|m| m.len() == part.spec.bytes);
        if already_present {
            let _ = events.try_send(HexPrepareEvent::Phase(HexPreparePhase::Verifying));
            wake();
            match verify_file_cancellable(part.path.clone(), part.spec, cancel).await {
                VerifyOutcome::Match => {
                    seal_part(part, engine_dir)?;
                    part.ready = true;
                    part.download_bytes = 0;
                    continue;
                }
                VerifyOutcome::Cancelled => return Err(RunError::Cancelled),
                VerifyOutcome::Mismatch => {
                    ensure_stopped();
                    let _ = fs::remove_file(&part.path);
                }
            }
        }
        if part.offset >= part.spec.bytes {
            let _ = fs::remove_file(&part.partial);
            part.offset = 0;
        }
        part.download_bytes = part.spec.bytes.saturating_sub(part.offset);
    }
    Ok(parts
        .iter()
        .filter(|p| !p.ready)
        .map(|p| p.download_bytes)
        .sum())
}

pub(super) fn publish_downloaded_part(
    part: &PartInspection,
    engine_dir: &Path,
    stop_service: impl FnOnce(),
) -> Result<(), HexPrepareError> {
    stop_service();
    fs::rename(&part.partial, &part.path).map_err(|_| HexPrepareError::Failed)?;
    seal_part(part, engine_dir)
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
    match outcome {
        Ok(()) if is_cancelled(&cancel) => {
            let _ = events.send(HexPrepareEvent::Cancelled).await;
            wake();
        }
        Ok(()) => {
            super::super::super::invalidate_dictation_route_cache(Some(wake.clone()));
            let _ = events.send(HexPrepareEvent::Prepared).await;
            wake();
        }
        Err(RunError::Cancelled) => {
            let _ = events.send(HexPrepareEvent::Cancelled).await;
            wake();
        }
        Err(RunError::Prepare(_)) if is_cancelled(&cancel) => {
            let _ = events.send(HexPrepareEvent::Cancelled).await;
            wake();
        }
        Err(RunError::Prepare(err)) => {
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
) -> Result<(), RunError> {
    let _lock = super::super::super::cancellable_or_shutdown(cancel, acquire_cache_lock(root))
        .await
        .ok_or(RunError::Cancelled)??;
    let (version_dir, engine_dir, engine_spec, mut parts) =
        inspect_parts(root).ok_or(HexPrepareError::Failed)?;
    let current_id = plan_id_for_parts(&parts);
    if current_id != expected_plan_id {
        return Err(RunError::Prepare(HexPrepareError::PlanChanged));
    }
    fs::create_dir_all(&engine_dir).map_err(|_| HexPrepareError::Failed)?;
    fs::create_dir_all(version_dir.join("models")).map_err(|_| HexPrepareError::Failed)?;

    let total_bytes = prepare_existing_parts(
        &mut parts,
        &engine_dir,
        cancel,
        events,
        wake,
        super::super::stop_service,
    )
    .await?;

    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| HexPrepareError::Failed)?;

    let mut downloaded = 0u64;
    for part in &parts {
        if is_cancelled(cancel) {
            return Err(RunError::Cancelled);
        }
        if part.ready {
            continue;
        }
        let offset = part.offset;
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
            if err == RunError::Prepare(HexPrepareError::PlanChanged) && offset > 0 {
                let _ = fs::remove_file(&part.partial);
            }
            return Err(err);
        }
        downloaded = downloaded.saturating_add(part.spec.bytes.saturating_sub(offset));

        let _ = events.try_send(HexPrepareEvent::Phase(HexPreparePhase::Verifying));
        wake();
        match verify_file_cancellable(part.partial.clone(), part.spec, cancel).await {
            VerifyOutcome::Match => {}
            VerifyOutcome::Cancelled => return Err(RunError::Cancelled),
            VerifyOutcome::Mismatch => {
                let _ = fs::remove_file(&part.partial);
                return Err(RunError::Prepare(HexPrepareError::PlanChanged));
            }
        }
        if is_cancelled(cancel) {
            return Err(RunError::Cancelled);
        }
        publish_downloaded_part(part, &engine_dir, super::super::stop_service)?;
    }

    let _ = events.try_send(HexPrepareEvent::Phase(HexPreparePhase::Verifying));
    wake();
    super::super::stop_service();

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
        return Err(RunError::Prepare(HexPrepareError::Failed));
    }
    Ok(())
}
