//! Persistence, cross-process disk synchronization, and async registry operations for paired devices.
use super::{
    Device, Devices, Document, Fail, INVITATION_FULL, MAX_DEVICES, MAX_REGISTRY_BYTES, PAIRING_RATE_LIMITED,
    PreparedDevice, TOUCH_INTERVAL, approval, entropy, hash, hex,
};
use crate::{Shared, shared::panic_guard::Lock};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::Value;
use std::{
    collections::HashSet,
    fs,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const FAST_SWEEP_INTERVAL: Duration = Duration::from_millis(250);
const DISK_SYNC_INTERVAL: Duration = Duration::from_secs(1);

pub(super) fn sweep_interval(needs_fast: bool, has_remote_surface: bool) -> Option<Duration> {
    if needs_fast {
        Some(FAST_SWEEP_INTERVAL)
    } else if has_remote_surface {
        Some(DISK_SYNC_INTERVAL)
    } else {
        None
    }
}

/// Expired pairings and sessions leave the registry within 250 ms; changes written by other
/// processes sharing the same data folder are picked up within ~1 s when remote access or a
/// persisted registry is active. When local-only and idle, the task parks with zero timer ticks
/// until notified.
pub async fn sweep(app: Shared, stop: CancellationToken) {
    sweep_with_hook(app, stop, || {}).await;
}

pub(super) async fn sweep_with_hook(app: Shared, stop: CancellationToken, mut on_tick: impl FnMut()) {
    let Some(devices) = app.devices.clone() else { return };
    let wake = devices.lock().unwrap().sweep_wake();
    let mut last_sync = tokio::time::Instant::now();
    loop {
        let notified = wake.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        let (delay, remote) = {
            let d = devices.lock().unwrap();
            let fast = d.needs_fast_sweep();
            let remote = d.has_remote_surface();
            (sweep_interval(fast, remote), remote)
        };
        match delay {
            None => {
                tokio::select! {
                    biased;
                    _ = stop.cancelled() => break,
                    _ = notified => {}
                }
            }
            Some(wait) => {
                tokio::select! {
                    biased;
                    _ = stop.cancelled() => break,
                    _ = notified => {}
                    _ = tokio::time::sleep(wait) => {}
                }
            }
        }
        on_tick();
        if (remote || devices.lock().unwrap().has_remote_surface()) && last_sync.elapsed() >= DISK_SYNC_INTERVAL {
            sync_from_disk(&app, SyncMode::Sweep).await;
            last_sync = tokio::time::Instant::now();
        }
        let (expired_approvals, needs_preview_flush) = {
            let mut d = devices.lock().unwrap();
            if d.needs_fast_sweep() {
                d.prune();
                let expired = d.approvals.prune(Instant::now());
                (expired, d.has_pending_preview_revocations())
            } else {
                (false, false)
            }
        };
        if needs_preview_flush {
            flush_preview_revocations(&app, &devices).await;
        }
        if expired_approvals {
            approval::changed(&app);
        }
    }
}

pub(super) enum DiskRead {
    Unchanged,
    Missing,
    Updated(Document, [u8; 32]),
}

pub(super) enum SyncMode {
    Sweep,
    LocalRead,
}

pub(super) async fn flush_preview_revocations(app: &Shared, devices: &Arc<Lock<Devices>>) {
    let gate = devices.lock().unwrap().preview_flush_gate.clone();
    let _flush = gate.lock().await;
    loop {
        let (wanted, need_all, revoked_devices) = {
            let mut d = devices.lock().unwrap();
            let wanted = d.preview_revoke_wanted;
            let need_all = d.has_pending_revoke_all_previews();
            let revoked_devices: Vec<Uuid> = d.pending_preview_revocations.drain().collect();
            (wanted, need_all, revoked_devices)
        };
        if !need_all && revoked_devices.is_empty() {
            break;
        }
        if need_all {
            app.previews.revoke_devices();
            let mut d = devices.lock().unwrap();
            if d.preview_revoke_done < wanted {
                d.preview_revoke_done = wanted;
            }
        }
        for id in revoked_devices {
            app.previews.revoke_device(id);
            app.push.revoke_device(id);
        }
    }
}

/// Synchronizes the in-memory device registry with changes persisted by other processes on the
/// same configuration folder, cancelling live streams and previews for revoked/expired devices
/// and applying preview policy changes.
pub(super) async fn sync_from_disk(app: &Shared, mode: SyncMode) {
    let Some(devices) = app.devices.clone() else { return };
    let gate = devices.lock().unwrap().persist_gate.clone();
    // Local reads wait for publication; the sweep can retry on its next tick.
    let io = match mode {
        SyncMode::Sweep => match gate.try_lock_owned() {
            Ok(io) => io,
            Err(_) => return,
        },
        SyncMode::LocalRead => gate.lock_owned().await,
    };
    let (file, persisted, known_digest, route) = {
        let d = devices.lock().unwrap();
        (d.file.clone(), d.persisted, d.disk_digest, d.doc.route.clone())
    };
    let read = tokio::task::spawn_blocking(move || match Devices::read_disk_if_changed(&file, known_digest) {
        Ok(DiskRead::Missing) if persisted => {
            let _lock = lock_registry_file(&file).ok()?;
            match Devices::read_disk_if_changed(&file, known_digest) {
                Ok(DiskRead::Missing) => Some((Document { version: 1, route, ..Default::default() }, None, false)),
                Ok(DiskRead::Updated(doc, digest)) => Some((doc, Some(digest), true)),
                _ => None,
            }
        }
        Ok(DiskRead::Updated(doc, digest)) => Some((doc, Some(digest), true)),
        _ => None,
    })
    .await
    .ok()
    .flatten();
    if let Some((doc, digest, next_persisted)) = read {
        let mut d = devices.lock().unwrap();
        d.apply_disk_sync(doc, digest, next_persisted);
    }
    drop(io);
    let should_flush = matches!(mode, SyncMode::LocalRead) || devices.lock().unwrap().has_pending_preview_revocations();
    if should_flush {
        flush_preview_revocations(app, &devices).await;
    }
}

pub(super) fn make_device(
    name: String,
    origin: Option<&str>,
    server: bool,
    approved_by: Option<String>,
) -> Result<(Device, String), Fail> {
    let token = URL_SAFE_NO_PAD.encode(entropy::<32>()?);
    let now = crate::now();
    let visible: String = name.chars().filter(|c| !c.is_ascii_control()).collect();
    let name = String::from_utf16_lossy(&visible.trim().encode_utf16().take(80).collect::<Vec<_>>());
    let d = Device {
        id: Uuid::new_v4(),
        name: if name.is_empty() { "Device".into() } else { name },
        token_hash: hex(&hash(&token)),
        created_at: now.clone(),
        last_seen_at: now,
        origin: origin.map(str::to_owned),
        push_epoch: None,
        server,
        approved_by,
        invitation: None,
    };
    Ok((d, token))
}

pub(super) fn register_device(
    doc: &mut Document,
    prepared: PreparedDevice,
) -> Result<(Value, Option<Uuid>), &'static str> {
    let PreparedDevice { mut device, invitation_lookup, .. } = prepared;
    doc.devices.retain(Device::live);
    if let Some((hashed, mut refusal)) = invitation_lookup {
        let invite = doc.invitations.iter_mut().find(|invite| {
            if !invite.matches_hash(&hashed) {
                return false;
            }
            if let Some(reason) = invite.unusable_reason() {
                refusal = reason;
                return false;
            }
            true
        });
        let invite = invite.ok_or(refusal)?;
        if doc.devices.len() >= MAX_DEVICES {
            return Err(INVITATION_FULL);
        }
        device.invitation = Some(invite.consume());
    }
    let public = device.public();
    let evicted = doc.add_device(device);
    Ok((public, evicted))
}

pub(super) fn lock_registry_file(file: &Path) -> Result<fs::File, Fail> {
    if let Some(parent) = file.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let lock_path = file.with_extension("json.lock");
    let mut opts = fs::OpenOptions::new();
    opts.create(true).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let lock_file = opts.open(lock_path)?;
    lock_file.lock()?;
    Ok(lock_file)
}

pub(super) fn persist_doc(file: &Path, doc: &Document) -> Result<(), Fail> {
    persist_doc_with(file, doc, |temporary, target| fs::rename(temporary, target))
}

pub(super) fn persist_doc_with(
    file: &Path,
    doc: &Document,
    publish: impl FnOnce(&Path, &Path) -> std::io::Result<()>,
) -> Result<(), Fail> {
    let mut bytes = serde_json::to_vec_pretty(doc)?;
    bytes.push(b'\n');
    if bytes.len() > MAX_REGISTRY_BYTES {
        return Err("Device registry exceeds limit".into());
    }
    Ok(crate::auth::tls::write_private_with(file, &bytes, publish)?)
}

pub(super) async fn mutate_persisted_async<R, F>(
    devices: &Arc<Lock<Devices>>,
    update: F,
) -> Result<Result<R, &'static str>, String>
where
    R: Send + 'static,
    F: FnOnce(&mut Document) -> Result<R, &'static str> + Send + 'static,
{
    access_persisted_async(devices, true, |file, doc| match update(doc) {
        Ok(result) => {
            persist_doc(file, doc).map_err(|e| e.to_string())?;
            Ok(Ok((result, true)))
        }
        Err(reason) => Ok(Err(reason)),
    })
    .await
}

/// Serializes registry access across backends and offloads the blocking file lock and disk I/O
/// inside a detached task. Caller cancellation cannot release the gate before publication.
pub(super) async fn access_persisted_async<R, E, F>(
    devices: &Arc<Lock<Devices>>,
    allow_missing: bool,
    update: F,
) -> Result<Result<R, E>, String>
where
    R: Send + 'static,
    E: Send + 'static,
    F: FnOnce(&Path, &mut Document) -> Result<Result<(R, bool), E>, String> + Send + 'static,
{
    let devices = devices.clone();
    tokio::spawn(async move {
        let gate = devices.lock().unwrap().persist_gate.clone();
        let io = gate.lock_owned().await;
        let (file, fallback, persisted, pending_ids) = {
            let d = devices.lock().unwrap();
            (d.file.clone(), d.doc.clone(), d.persisted, d.pending_revocations.keys().copied().collect::<HashSet<_>>())
        };
        let pending_for_task = pending_ids.clone();
        let live = devices.clone();
        let (io, outcome) = tokio::task::spawn_blocking(move || {
            let res = (|| -> Result<Result<(Option<(Document, bool)>, R), E>, String> {
                let _lock = lock_registry_file(&file).map_err(|e| e.to_string())?;
                let mut doc = match Devices::read_disk(&file).map_err(|e| e.to_string())? {
                    Some(disk) => disk,
                    None if !allow_missing => return Err("Missing device registry".into()),
                    None if persisted => Document { version: 1, route: fallback.route, ..Default::default() },
                    None => fallback,
                };
                let disk_previews_disabled = doc.previews == Some(false);
                doc.merge_activity(&live.lock().unwrap().doc);
                if !pending_for_task.is_empty() {
                    doc.devices.retain(|d| !pending_for_task.contains(&d.id));
                }
                let (result, written) = match update(&file, &mut doc)? {
                    Ok(result) => result,
                    Err(reason) => return Ok(Err(reason)),
                };
                let force_revoke = disk_previews_disabled && doc.previews != Some(false);
                Ok(Ok((written.then_some((doc, force_revoke)), result)))
            })();
            (io, res)
        })
        .await
        .map_err(|e| format!("Device registry task failed: {e}"))?;
        let (saved, result) = match outcome? {
            Ok(saved) => saved,
            Err(reason) => return Ok(Err(reason)),
        };
        if let Some((doc, force_revoke)) = saved {
            let mut d = devices.lock().unwrap();
            d.apply_persisted_doc(doc, &pending_ids, true, force_revoke);
        }
        drop(io);
        Ok(Ok(result))
    })
    .await
    .map_err(|e| format!("Device registry task failed: {e}"))?
}

pub async fn set_starts_on_launch_async(devices: &Arc<Lock<Devices>>, enabled: bool) -> Result<(), String> {
    let devices = devices.clone();
    tokio::spawn(async move {
        let gate = devices.lock().unwrap().persist_gate.clone();
        let io = gate.lock_owned().await;
        let (file, fallback, persisted, starts_on_launch, pending_ids) = {
            let d = devices.lock().unwrap();
            (
                d.file.clone(),
                d.doc.clone(),
                d.persisted,
                d.starts_on_launch(),
                d.pending_revocations.keys().copied().collect::<HashSet<_>>(),
            )
        };
        let pending_for_task = pending_ids.clone();
        let (io, outcome) = tokio::task::spawn_blocking(move || {
            let res = (|| -> Result<Option<(Document, bool, bool)>, String> {
                let _lock = lock_registry_file(&file).map_err(|e| e.to_string())?;
                let disk = Devices::read_disk(&file).map_err(|e| e.to_string())?;
                if !enabled && disk.is_none() && !persisted && !starts_on_launch {
                    return Ok(None);
                }
                let deleted = disk.is_none() && persisted;
                if !enabled && deleted {
                    return Ok(Some((
                        Document { version: 1, route: fallback.route, ..Default::default() },
                        false,
                        false,
                    )));
                }
                let mut doc = match disk {
                    Some(disk) => disk,
                    None if deleted => Document { version: 1, route: fallback.route, ..Default::default() },
                    None => fallback,
                };
                if !pending_for_task.is_empty() {
                    doc.devices.retain(|d| !pending_for_task.contains(&d.id));
                }
                if enabled && !deleted && doc.enabled == Some(true) && persisted && pending_for_task.is_empty() {
                    return Ok(Some((doc, false, true)));
                }
                doc.enabled = Some(enabled);
                persist_doc(&file, &doc).map_err(|e| e.to_string())?;
                Ok(Some((doc, true, true)))
            })();
            (io, res)
        })
        .await
        .map_err(|e| format!("Device registry task failed: {e}"))?;
        let outcome = outcome?;
        if let Some((doc, wrote, next_persisted)) = outcome {
            let mut d = devices.lock().unwrap();
            if !next_persisted {
                d.persisted = false;
            }
            d.apply_persisted_doc(doc, &pending_ids, wrote, false);
        }
        drop(io);
        Ok(())
    })
    .await
    .map_err(|e| format!("Device registry task failed: {e}"))?
}

/// The stable tunnel route, persisted on first use so hosts that never enable Remote Control write nothing.
pub async fn route_async(devices: &Arc<Lock<Devices>>) -> Result<String, String> {
    {
        let d = devices.lock().unwrap();
        if d.persisted {
            return Ok(d.doc.route.clone());
        }
    }
    Ok(mutate_persisted_async(devices, |doc| Ok(doc.route.clone())).await??)
}

pub async fn authenticate_async(
    devices: &Arc<Lock<Devices>>,
    token: &str,
    origin: Option<&str>,
    tunnel_active: bool,
) -> Option<(Uuid, CancellationToken)> {
    let (id, is_tunnel) = {
        let mut d = devices.lock().unwrap();
        let (id, is_tunnel, needs_persist) = d.match_token(token, origin, tunnel_active)?;
        if !needs_persist {
            return Some((id, d.principal_token(id, is_tunnel)));
        }
        (id, is_tunnel)
    };
    let hashed = hex(&hash(token));
    let expected_origin = origin.map(str::to_owned);
    let devices = devices.clone();
    tokio::spawn(async move {
        let matches = |d: &Device| {
            d.id == id
                && bool::from(d.token_hash.as_bytes().ct_eq(hashed.as_bytes()))
                && d.origin == expected_origin
                && d.live()
        };
        let gate = devices.lock().unwrap().persist_gate.clone();
        let io = gate.lock_owned().await;
        // Re-check `written` under `persist_gate` to collapse concurrent touches into one write.
        let (file, fallback, persisted, pending_ids) = {
            let mut d = devices.lock().unwrap();
            if d.disabled_by_admin || d.revocation_locked || !d.doc.devices.iter().any(&matches) {
                d.drop_principal(id);
                return None;
            }
            if d.written.get(&id).is_some_and(|t| t.elapsed() < TOUCH_INTERVAL) {
                return Some((id, d.principal_token(id, is_tunnel)));
            }
            (d.file.clone(), d.doc.clone(), d.persisted, d.pending_revocations.keys().copied().collect::<HashSet<_>>())
        };
        let pending_for_task = pending_ids.clone();
        let live = devices.clone();
        let hashed_for_task = hashed.clone();
        let origin_for_task = expected_origin.clone();
        let (io, outcome) = tokio::task::spawn_blocking(move || {
            let res = (|| -> Result<(Document, bool, bool), String> {
                let _lock = lock_registry_file(&file).map_err(|e| e.to_string())?;
                let mut doc = match Devices::read_disk(&file).map_err(|e| e.to_string())? {
                    Some(disk) => disk,
                    None if persisted => {
                        return Ok((
                            Document { version: 1, route: fallback.route, ..Default::default() },
                            false,
                            false,
                        ));
                    }
                    None => fallback,
                };
                doc.merge_activity(&live.lock().unwrap().doc);
                if !pending_for_task.is_empty() {
                    doc.devices.retain(|d| !pending_for_task.contains(&d.id));
                }
                let still_present = doc.devices.iter().any(|d| {
                    d.id == id
                        && bool::from(d.token_hash.as_bytes().ct_eq(hashed_for_task.as_bytes()))
                        && d.origin == origin_for_task
                        && d.live()
                });
                persist_doc(&file, &doc).map_err(|e| e.to_string())?;
                Ok((doc, still_present, true))
            })();
            (io, res)
        })
        .await
        .ok()?;
        let (doc, still_present, wrote) = outcome.ok()?;
        let mut d = devices.lock().unwrap();
        if !wrote {
            d.persisted = false;
        }
        d.apply_persisted_doc(doc, &pending_ids, wrote, false);
        drop(io);
        if !still_present || d.disabled_by_admin || d.revocation_locked || !d.doc.devices.iter().any(&matches) {
            d.drop_principal(id);
            return None;
        }
        d.written.insert(id, Instant::now());
        Some((id, d.principal_token(id, is_tunnel)))
    })
    .await
    .ok()?
}

pub(super) async fn exchange_async(
    app: &Shared,
    devices: &Arc<Lock<Devices>>,
    code: &str,
    name: String,
    origin: Option<&str>,
    tunnel_active: bool,
    server: bool,
) -> Result<Result<(Value, String), &'static str>, String> {
    let (prepared, permit) = {
        let mut d = devices.lock().unwrap();
        let prepared = match d.prepare_exchange(code, name, origin, tunnel_active, server).map_err(|e| e.to_string())? {
            Ok(prepared) => prepared,
            Err(reason) => return Ok(Err(reason)),
        };
        let permit = if prepared.invitation_lookup.is_some() {
            match d.invitation_lookups.clone().try_acquire_owned() {
                Ok(permit) => Some(permit),
                Err(_) => return Ok(Err(PAIRING_RATE_LIMITED)),
            }
        } else {
            None
        };
        (prepared, permit)
    };
    let app = app.clone();
    let devices = devices.clone();
    tokio::spawn(async move {
        // A dropped request leaves its registry work running; the work owns the slot.
        let _permit = permit;
        let (public, token, evicted) = match mutate_persisted_async(&devices, move |doc| {
            let token = prepared.token.clone();
            let (public, evicted) = register_device(doc, prepared)?;
            Ok((public, token, evicted))
        })
        .await?
        {
            Ok(paired) => paired,
            Err(reason) => return Ok(Err(reason)),
        };
        if let Some(id) = evicted {
            devices.lock().unwrap().drop_principal(id);
            app.previews.revoke_device(id);
            app.push.revoke_device(id);
        }
        approval::changed(&app);
        Ok(Ok((public, token)))
    })
    .await
    .map_err(|e| format!("Device pairing task failed: {e}"))?
}
