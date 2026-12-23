use super::super::{provision, readiness::Owner};
use super::{Installation, LEASE_IO, SERIAL, STATE, lease, retire, status, sync, write_status};
use crate::Shared;
use std::{sync::Arc, time::Duration};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

/// `OpenCodeSharedService.connect`: a new connection is provisioned before its first use (a
/// workspace opening, the event stream) returns; a failed attempt leaves it usable and the next
/// acquisition tries again. Shares one detached flight per endpoint so concurrent or timed-out
/// callers never pile tasks behind `SERIAL` or orphan in-flight leases.
pub async fn prepare(app: &Shared, endpoint: &Arc<crate::opencode::Endpoint>) {
    if !app.native.current(endpoint) {
        return;
    }
    let (notify, owner) = {
        let mut state = STATE.lock().unwrap();
        if !state.active
            || (state.current.is_some() && state.prepared.as_ref().is_some_and(|p| Arc::ptr_eq(p, endpoint)))
        {
            return;
        }
        if let Some((current, notify)) = &state.preparing
            && Arc::ptr_eq(current, endpoint)
        {
            (notify.clone(), false)
        } else {
            let notify = Arc::new(Notify::new());
            state.preparing = Some((endpoint.clone(), notify.clone()));
            (notify, true)
        }
    };
    if owner {
        let app = app.clone();
        let endpoint = endpoint.clone();
        let done = notify.clone();
        tokio::spawn(async move {
            prepare_inner(&app, &endpoint).await;
            let mut state = STATE.lock().unwrap();
            if state.preparing.as_ref().is_some_and(|(ep, _)| Arc::ptr_eq(ep, &endpoint)) {
                state.preparing = None;
            }
            done.notify_waiters();
        });
    }
    loop {
        let notified = notify.notified();
        {
            let state = STATE.lock().unwrap();
            if !state.active
                || !state.preparing.as_ref().is_some_and(|(ep, n)| Arc::ptr_eq(ep, endpoint) && Arc::ptr_eq(n, &notify))
            {
                return;
            }
        }
        notified.await;
    }
}

async fn prepare_inner(app: &Shared, endpoint: &Arc<crate::opencode::Endpoint>) {
    let _serial = SERIAL.lock().await;
    if !app.native.current(endpoint) {
        return;
    }
    let stop = {
        let state = STATE.lock().unwrap();
        if !state.active
            || (state.current.is_some() && state.prepared.as_ref().is_some_and(|p| Arc::ptr_eq(p, endpoint)))
        {
            return;
        }
        state.stop.clone()
    };
    connection_at(app, Some(endpoint), stop.as_ref()).await;
}

pub(super) async fn connection_at(
    app: &Shared,
    endpoint: Option<&Arc<crate::opencode::Endpoint>>,
    stop: Option<&CancellationToken>,
) {
    STATE.lock().unwrap().connections += 1;
    let discovered = {
        let discover = async {
            match endpoint {
                Some(endpoint) => provision::discovery_at(app, endpoint).await,
                None => provision::discovery(app).await,
            }
        };
        let retired = async {
            if let Some(ep) = endpoint {
                app.native.wait_retired(ep).await;
            } else {
                std::future::pending::<()>().await;
            }
        };
        let stopped = async {
            if let Some(stop) = stop {
                stop.cancelled().await;
            } else {
                std::future::pending::<()>().await;
            }
        };
        tokio::select! {
            biased;
            _ = stopped => Err("Plugin lifecycle stopping".into()),
            _ = retired => Err("OpenCode connection replaced during plugin discovery".into()),
            res = discover => res,
        }
    };
    let outcome = match discovered {
        Err(e) => Err(e),
        Ok(paths) => {
            let known = STATE.lock().unwrap().installations.iter().position(|i| i.paths.config == paths.config);
            match known {
                Some(index) => sync::renew_installation(index).await.map(|()| (index, false)),
                None => {
                    if endpoint.is_some_and(|ep| !app.native.current(ep))
                        || stop.is_some_and(CancellationToken::is_cancelled)
                    {
                        Err("OpenCode connection replaced before plugin installation".into())
                    } else {
                        let (target, mut chosen) = (paths.clone(), STATE.lock().unwrap().features.clone());
                        let app_check = app.clone();
                        let ep_check = endpoint.cloned();
                        let stop_check = stop.cloned();
                        // Compute lease contents (which may read `config.yaml` for Memory) AND run
                        // installation + STATE registration under `LEASE_IO` inside `spawn_blocking`
                        // so neither the single-thread Tokio executor nor `LEASE_IO` blocks on
                        // config I/O and shutdown can never leave an unregistered `.lease` file.
                        // Lock order is strictly `LEASE_IO` -> `STATE`.
                        tokio::task::spawn_blocking(move || {
                            // An older CodeNomad can have installed it again.
                            if crate::mission_files::present(&app_check) {
                                provision::retire_shims(&target, &[retire::MISSIONS]).map_err(|e| e.to_string())?;
                                chosen.retain(|feature| *feature != retire::MISSIONS);
                            }
                            let written: Vec<String> = chosen.iter().map(|f| lease::content(&app_check, f)).collect();
                            let _io = LEASE_IO.read().unwrap();
                            let still_current = || {
                                !stop_check.as_ref().is_some_and(CancellationToken::is_cancelled)
                                    && ep_check.as_ref().is_none_or(|ep| app_check.native.current(ep))
                                    && STATE.lock().unwrap().active
                            };
                            if !still_current() {
                                return Err("OpenCode connection replaced before plugin installation".into());
                            }
                            let mut done = Vec::new();
                            for (feature, lease) in chosen.into_iter().zip(&written) {
                                let result = provision::payloads(feature).and_then(|(b, p)| {
                                    provision::install_checked(
                                        feature,
                                        &b,
                                        p.as_deref(),
                                        &target,
                                        lease,
                                        still_current,
                                        &mut done,
                                    )
                                });
                                match result {
                                    Ok(i) => done.push(i),
                                    // A failed attempt relinquishes only its own new leases
                                    // (including any lease whose immediate rollback failed);
                                    // record leftovers so shutdown retries their removal.
                                    Err(e) => {
                                        if !done.is_empty() && provision::dispose_checked(&done).is_err() {
                                            STATE.lock().unwrap().stranded.push(done);
                                        }
                                        return Err(format!(
                                            "Failed to provision bundled desktop plugins for the current connection: {e}"
                                        ));
                                    }
                                }
                            }
                            let mut state = STATE.lock().unwrap();
                            if !state.active
                                || stop_check.as_ref().is_some_and(CancellationToken::is_cancelled)
                                || ep_check.as_ref().is_some_and(|ep| !app_check.native.current(ep))
                            {
                                drop(state);
                                if provision::dispose_checked(&done).is_err() {
                                    STATE.lock().unwrap().stranded.push(done);
                                }
                                return Err("OpenCode connection replaced during plugin provisioning".into());
                            }
                            let readiness = done
                                .iter()
                                .find(|i| i.feature == "codenomad")
                                .map(|i| Arc::new(Owner::new(i.lease.clone())));
                            for i in &done {
                                println!("plugin-provision {} {}", i.feature, i.sha256);
                            }
                            let ready = vec![false; done.len()];
                            let active_sha256 = vec![None; done.len()];
                            let nudged = vec![false; done.len()];
                            let stale = vec![false; done.len()];
                            state.installations.push(Installation {
                                paths: target,
                                features: done,
                                written,
                                readiness,
                                ready,
                                active_sha256,
                                nudged,
                                stale,
                                since: tokio::time::Instant::now(),
                            });
                            crate::shared::plugin_lease_sync().notify_one();
                            Ok((state.installations.len() - 1, true))
                        })
                        .await
                        .unwrap_or_else(|_| Err("Provisioning task failed".into()))
                    }
                }
            }
        }
    };
    let (snapshot, stale_install) = {
        let mut state = STATE.lock().unwrap();
        let mut stale_install = None;
        match outcome {
            Ok((index, fresh)) => {
                if !state.active
                    || stop.is_some_and(CancellationToken::is_cancelled)
                    || endpoint.is_some_and(|ep| !app.native.current(ep))
                {
                    // Move a freshly added installation directly from `installations` into
                    // `stranded` while still holding `STATE` so shutdown can never observe a gap
                    // where the lease is in neither list (TS `desktop-plugin-lifecycle.ts:99-117`).
                    if fresh && index < state.installations.len() {
                        let removed = state.installations.remove(index);
                        if state.current.is_some_and(|c| c == index) {
                            state.current = None;
                        } else if let Some(c) = &mut state.current
                            && *c > index
                        {
                            *c -= 1;
                        }
                        state.stranded.push(removed.features);
                        stale_install = removed.readiness;
                    }
                    state.current = None;
                    state.prepared = None;
                } else {
                    state.current = Some(index);
                    state.prepared = endpoint.cloned();
                    super::AGENTS_CHANGED.notify_one();
                    state.reported.clear();
                    state.last = None;
                    if !fresh {
                        println!("plugin-provision connection {} reused", state.connections);
                    }
                }
            }
            Err(message) => {
                // `provisionDesktopPlugins`: once per distinct failure until a success.
                if state.reported.insert(message.clone()) {
                    eprintln!("plugin-provision error: {message}");
                }
                state.current = None;
                state.prepared = None;
                state.last = Some(message);
            }
        }
        (status(app, &state), stale_install)
    };
    if let Some(owner) = stale_install {
        let _ = tokio::time::timeout(Duration::from_secs(1), owner.close()).await;
    }
    let has_stranded = !STATE.lock().unwrap().stranded.is_empty();
    if has_stranded {
        let _ = tokio::task::spawn_blocking(move || {
            // Take exclusive `LEASE_IO.write()` so a concurrent `sync()` worker cannot recreate
            // a disposed lease, and keep any failed removal in `state.stranded` for shutdown.
            let _io = LEASE_IO.write().unwrap();
            let pending = std::mem::take(&mut STATE.lock().unwrap().stranded);
            let mut failed = Vec::new();
            for features in pending {
                if provision::dispose_checked(&features).is_err() {
                    failed.push(features);
                }
            }
            if !failed.is_empty() {
                STATE.lock().unwrap().stranded.extend(failed);
            }
        })
        .await;
    }
    write_status(snapshot).await;
}
