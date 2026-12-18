use super::{LEASE_IO, READY_WAIT, STATE, lease, status, write_status};
use crate::{
    Shared,
    extensions::{artifact, provision},
};
use std::{fs, io, time::Duration};

const READY_NUDGE_AFTER: Duration = Duration::from_secs(4);

/// Recover a missing lease at the same name so the readiness owner stays bound to it.
fn renew_lease(installed: &provision::Installed, written: &str) -> io::Result<()> {
    installed.check_presence(true)?;
    let lease = &installed.lease;
    crate::bench::checked_fixture_path(lease)?;
    let mut opts = fs::OpenOptions::new();
    opts.write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    match opts.open(lease) {
        Ok(file) if artifact::names(&file, lease) => file.set_modified(std::time::SystemTime::now()),
        Ok(_) => Err(io::Error::other("Invalid plugin lease")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if fs::symlink_metadata(lease).is_err_and(|e| e.kind() == io::ErrorKind::NotFound) {
                artifact::write_replacing(lease, written.as_bytes())
            } else {
                Err(e)
            }
        }
        Err(e) => Err(e),
    }
}

/// Reconnect can precede the next heartbeat. Restore the retained leases before
/// advertising readiness, serialized with content rewrites and shutdown.
pub(super) async fn renew_installation(index: usize) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        let _io = LEASE_IO.write().unwrap();
        let leases: Vec<_> = {
            let state = STATE.lock().unwrap();
            let installation =
                state.installations.get(index).filter(|_| state.active).ok_or("Plugin lifecycle stopping")?;
            installation.features.iter().cloned().zip(installation.written.iter().cloned()).collect()
        };
        for (installed, written) in leases {
            renew_lease(&installed, &written).map_err(|e| format!("Failed to renew plugin lease: {e}"))?;
        }
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// `DesktopPluginLifecycle.sync`: compute desired lease content and rewrite/renew off-thread
/// with non-blocking POSIX opens so a replaced FIFO on `config.yaml` or a lease file can never
/// stall the Tokio thread or worker pool.
pub(super) async fn sync(app: &Shared, renew: bool) {
    let plan = {
        let state = STATE.lock().unwrap();
        let mut jobs = Vec::new();
        for (inst_idx, installation) in state.installations.iter().enumerate() {
            let elapsed = installation.since.elapsed();
            let in_window = elapsed <= READY_WAIT;
            for (feat_idx, feature) in installation.features.iter().enumerate() {
                let not_ready = !installation.ready[feat_idx];
                let check_ready = not_ready && (in_window || renew);
                let should_nudge = not_ready && !installation.nudged[feat_idx] && elapsed >= READY_NUDGE_AFTER;
                let mark_stale = not_ready && !installation.stale[feat_idx] && elapsed >= READY_WAIT;
                jobs.push((
                    inst_idx,
                    feat_idx,
                    feature.clone(),
                    installation.written[feat_idx].clone(),
                    check_ready,
                    should_nudge,
                    mark_stale,
                ));
            }
        }
        jobs
    };
    if plan.is_empty() {
        return;
    }
    let sync_app = app.clone();
    let results = tokio::task::spawn_blocking(move || {
        let mut out = Vec::with_capacity(plan.len());
        for (inst_idx, feat_idx, installed, prev_written, check_ready, should_nudge, mark_stale) in plan {
            let lease = &installed.lease;
            let wanted = lease::content(&sync_app, installed.feature);
            let rewrite = (wanted != prev_written).then_some(wanted);
            if rewrite.is_none() && !renew && !check_ready && !should_nudge && !mark_stale {
                continue;
            }
            let written = {
                let _io = LEASE_IO.read().unwrap();
                let still_registered = {
                    let state = STATE.lock().unwrap();
                    state.active
                        && state.installations.iter().any(|inst| inst.features.iter().any(|f| &f.lease == lease))
                };
                if !still_registered {
                    continue;
                }
                if let Some(wanted) = rewrite {
                    installed
                        .check_presence(true)
                        .and_then(|()| artifact::write_replacing(lease, wanted.as_bytes()))
                        .is_ok()
                        .then_some(wanted)
                } else {
                    if renew {
                        let _ = renew_lease(&installed, &prev_written);
                    }
                    None
                }
            };
            let ready_state =
                if check_ready { Some(provision::check_ready_marker(lease, &installed.sha256)) } else { None };
            let matched = matches!(ready_state, Some(provision::ReadyState::Matching));
            let did_nudge = if should_nudge && !matched {
                let _ = installed.nudge_shim();
                true
            } else {
                false
            };
            if written.is_some() || ready_state.is_some() || did_nudge || mark_stale {
                out.push((inst_idx, feat_idx, installed.lease, written, ready_state, did_nudge, mark_stale));
            }
        }
        out
    })
    .await
    .unwrap_or_default();
    if results.is_empty() {
        return;
    }
    let snapshot = {
        let mut state = STATE.lock().unwrap();
        let mut changed = false;
        for (inst_idx, feat_idx, lease, written, ready_state, did_nudge, mark_stale) in results {
            let Some(installation) = state.installations.get_mut(inst_idx) else { continue };
            let Some(feature) = installation.features.get(feat_idx) else { continue };
            if feature.lease != lease {
                continue;
            }
            if let Some(written) = written {
                installation.written[feat_idx] = written;
            }
            if did_nudge {
                installation.nudged[feat_idx] = true;
            }
            match ready_state {
                Some(provision::ReadyState::Matching) => {
                    if !installation.ready[feat_idx]
                        || installation.stale[feat_idx]
                        || installation.active_sha256[feat_idx].as_deref() != Some(feature.sha256.as_str())
                    {
                        installation.ready[feat_idx] = true;
                        installation.stale[feat_idx] = false;
                        installation.active_sha256[feat_idx] = Some(feature.sha256.clone());
                        changed = true;
                    }
                }
                Some(provision::ReadyState::Stale(observed)) => {
                    if installation.active_sha256[feat_idx] != observed {
                        installation.active_sha256[feat_idx] = observed;
                        changed = true;
                    }
                }
                Some(provision::ReadyState::Missing) | None => {}
            }
            if !installation.ready[feat_idx] && mark_stale && !installation.stale[feat_idx] {
                installation.stale[feat_idx] = true;
                changed = true;
                eprintln!(
                    "plugin-provision stale {} expected={} active={}",
                    feature.feature,
                    feature.sha256,
                    installation.active_sha256[feat_idx].as_deref().unwrap_or("none")
                );
            }
        }
        changed.then(|| status(app, &state))
    };
    if let Some(snapshot) = snapshot {
        write_status(snapshot).await;
    }
}
