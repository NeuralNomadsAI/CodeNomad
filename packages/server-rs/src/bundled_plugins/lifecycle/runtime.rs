use super::super::provision;
use super::{CONNECTED, LEASE_IO, SERIAL, STATE, provisioning, retire, status, sync, sync_schedule, write_status};
use crate::Shared;
use std::{sync::Arc, time::Duration};
use tokio_util::sync::CancellationToken;

/// The native event stream connected again: provision on this connection.
pub fn connected() {
    if STATE.lock().unwrap().active {
        CONNECTED.notify_one();
    }
}

pub fn start(
    app: &Shared,
    stop: CancellationToken,
) -> Result<Option<tokio::task::JoinHandle<Result<(), String>>>, String> {
    let mut features = provision::selected()?;
    if crate::missions::engine::present(app) {
        features.retain(|feature| *feature != retire::MISSIONS);
    }
    if features.is_empty() {
        return Ok(None);
    }
    {
        let mut state = STATE.lock().unwrap();
        state.active = true;
        state.expected = features.len();
        state.features = features;
        state.stop = Some(stop.clone());
    }
    let app = app.clone();
    Ok(Some(tokio::spawn(async move {
        // Renew active leases on an independent timer so slow reprovisioning discovery
        // (up to 15 s) never pauses lease renewal (TS `desktop-plugin-installation.ts:138-151`).
        let sync_app = app.clone();
        let sync_stop = stop.clone();
        let sync_task = tokio::spawn(async move {
            let schedule = || {
                let state = STATE.lock().unwrap();
                let checking = sync_schedule::checking_ready(
                    state.installations.iter().map(|i| (i.since, i.ready.as_slice())),
                    tokio::time::Instant::now(),
                );
                (!state.installations.is_empty(), checking)
            };
            sync_schedule::run_sync_loop(sync_stop, crate::shared::plugin_lease_sync(), schedule, |renew| {
                sync::sync(&sync_app, renew)
            })
            .await;
        });
        // A discovered daemon is first provisioned when its event stream connects.
        if let Some(endpoint) = app.native.endpoint() {
            tokio::select! {
                biased;
                _ = stop.cancelled() => {}
                _ = async {
                    let _serial = SERIAL.lock().await;
                    provisioning::connection_at(&app, Some(&endpoint), Some(&stop)).await;
                } => {}
            }
        }
        while !stop.is_cancelled() {
            tokio::select! {
                biased;
                _ = stop.cancelled() => break,
                _ = CONNECTED.notified() => {
                    tokio::select! {
                        biased;
                        _ = stop.cancelled() => break,
                        _ = async {
                            let _serial = SERIAL.lock().await;
                            let endpoint = app.native.endpoint();
                            let already_prepared = endpoint.as_ref().is_some_and(|ep| {
                                let state = STATE.lock().unwrap();
                                state.current.is_some()
                                    && state.prepared.as_ref().is_some_and(|prepared| Arc::ptr_eq(prepared, ep))
                            });
                            if !already_prepared {
                                provisioning::connection_at(&app, endpoint.as_ref(), Some(&stop)).await;
                            }
                        } => {}
                    }
                }
            }
        }
        // Mark inactive immediately so any in-flight `sync_leases` worker exits before rewriting
        // leases once it acquires `LEASE_IO`.
        {
            STATE.lock().unwrap().active = false;
        }
        let mut sync_task = sync_task;
        if tokio::time::timeout(Duration::from_secs(1), &mut sync_task).await.is_err() {
            sync_task.abort();
        }
        // Hold `SERIAL` briefly across shutdown cleanup so any finishing `prepare()` registers its
        // leases before we drain them; if `SERIAL` is still held past the cap, report failure so
        // shutdown never claims `complete` with a potentially unregistered in-flight lease.
        let serial_guard = tokio::time::timeout(Duration::from_secs(2), SERIAL.lock()).await.ok();
        let serial_timed_out = serial_guard.is_none();
        let (owners, mut leases, snapshot): (Vec<_>, Vec<_>, _) = {
            let mut state = STATE.lock().unwrap();
            state.active = false;
            let installations = std::mem::take(&mut state.installations);
            let stranded = std::mem::take(&mut state.stranded);
            state.current = None;
            state.prepared = None;
            let snapshot = status(&app, &state);
            let (owners, mut leases): (Vec<_>, Vec<_>) =
                installations.into_iter().map(|i| (i.readiness, i.features)).unzip();
            leases.extend(stranded);
            (owners, leases, snapshot)
        };
        let _ = tokio::time::timeout(Duration::from_secs(1), write_status(snapshot)).await;
        // Close all presence owners concurrently, waiting up to 6 s (matching `Owner::close`'s
        // pending-request drain window and TS `desktop-plugin-readiness.ts:174-182`) before
        // removing leases so `.prepare` folders drain cleanly.
        let close_results = futures_util::future::join_all(owners.into_iter().flatten().map(|owner| async move {
            match tokio::time::timeout(Duration::from_secs(6), owner.close()).await {
                Ok(Ok(())) => Ok(()),
                Ok(Err(e)) => Err(e),
                Err(_) => Err("Timed out closing plugin readiness owner during shutdown".into()),
            }
        }))
        .await;
        let close_err = close_results.into_iter().find_map(Result::err);
        // Hold `LEASE_IO` across disposal so a late `sync_leases` worker can never recreate a
        // deleted lease after shutdown cleanup; retry once after 250 ms (TS `shutdown.ts:135-146`).
        // Bound the wait so a stalled background `sync_leases` I/O call cannot hang shutdown forever.
        let disposed = tokio::time::timeout(
            Duration::from_secs(5),
            tokio::task::spawn_blocking(move || -> Result<(), String> {
                let _io = LEASE_IO.write().unwrap();
                leases.extend(std::mem::take(&mut STATE.lock().unwrap().stranded));
                let mut last_err = None;
                for attempt in 0..2 {
                    let mut first_err = None;
                    for features in &leases {
                        if let Err(e) = provision::dispose_checked(features)
                            && first_err.is_none()
                        {
                            first_err = Some(e.to_string());
                        }
                    }
                    if first_err.is_none() {
                        return Ok(());
                    }
                    last_err = first_err;
                    if attempt == 0 {
                        std::thread::sleep(Duration::from_millis(250));
                    }
                }
                Err(last_err.unwrap())
            }),
        )
        .await;
        drop(serial_guard);
        match disposed {
            Ok(Ok(Ok(()))) if !serial_timed_out && close_err.is_none() => Ok(()),
            Ok(Ok(Ok(()))) if serial_timed_out => {
                Err("Timed out waiting for in-flight plugin provisioning during shutdown".into())
            }
            Ok(Ok(Ok(()))) => Err(close_err.unwrap()),
            Ok(Ok(Err(e))) => Err(e),
            Ok(Err(e)) => Err(e.to_string()),
            Err(_) => Err("Timed out disposing plugin leases during shutdown".into()),
        }
    })))
}
