use super::{
    HostCommand, LocalHost,
    plan::{BootInputs, BootPlan, resolve_boot_plan},
    workers,
};
use crate::{backend::Backend, history::Result};
use codenomad_client::Receiver;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};

fn drain_close_reason(rx: &mpsc::Receiver<HostCommand>, child: &crate::host::ChildHost) {
    while let Ok(command) = rx.try_recv() {
        if let HostCommand::CloseReason(detail) = command {
            child.log_close_reason(&detail);
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn run_owner_loop<C>(
    ctx: &mut C,
    rx: &mpsc::Receiver<HostCommand>,
    force_stop: &AtomicBool,
    #[cfg(not(mobile))] keep_alive_while_attached: bool,
    #[cfg(not(mobile))] poll_interval: std::time::Duration,
    #[cfg(not(mobile))] mut has_attached: impl FnMut() -> bool,
    #[cfg(not(mobile))] mut try_retire: impl FnMut() -> bool,
    mut child_exited: impl FnMut(&mut C) -> bool,
    mut on_close_reason: impl FnMut(&mut C, String),
    mut on_renew: impl FnMut(&mut C, codenomad_client::Sender<crate::host::ManagedRenewal>),
) {
    let mut forced = force_stop.load(Ordering::SeqCst);
    while !forced {
        match rx.recv() {
            Ok(HostCommand::CloseReason(detail)) => on_close_reason(ctx, detail),
            Ok(HostCommand::Stop { force }) => {
                forced = force || force_stop.load(Ordering::SeqCst);
                break;
            }
            Ok(HostCommand::Renew(reply)) => on_renew(ctx, reply),
            Err(_) => break,
        }
    }
    #[cfg(mobile)]
    let _ = forced;
    #[cfg(not(mobile))]
    if keep_alive_while_attached && !forced && !force_stop.load(Ordering::SeqCst) {
        loop {
            while !force_stop.load(Ordering::SeqCst) && !child_exited(ctx) && has_attached() {
                match rx.recv_timeout(poll_interval) {
                    Ok(HostCommand::CloseReason(detail)) => on_close_reason(ctx, detail),
                    Ok(HostCommand::Stop { force: true }) => return,
                    Ok(HostCommand::Stop { force: false })
                    | Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Ok(HostCommand::Renew(reply)) => on_renew(ctx, reply),
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        std::thread::sleep(poll_interval);
                    }
                }
            }
            if force_stop.load(Ordering::SeqCst) || child_exited(ctx) {
                break;
            }
            // Close the TOCTOU window between `has_attached() == false` and releasing the
            // coordinator: advertise `Inactive` first, then re-verify no attached window
            // acquired the lock before that state became visible.
            if try_retire() {
                break;
            }
        }
    }
    #[cfg(mobile)]
    let _ = &mut child_exited;
}

pub fn start(wake: rune::Waker) -> Option<Receiver<Result<(Backend, LocalHost)>>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let plan = resolve_boot_plan(BootInputs {
        backend: super::super::setting("RUNE_BACKEND"),
        server_bin: super::super::setting("RUNE_SERVER_BIN"),
        host_root: super::super::setting("RUNE_HOST_ROOT"),
        profile: super::super::setting("CODENOMAD_PROFILE"),
        persistent: super::super::setting("RUNE_HOST_PERSISTENT"),
        no_autolaunch: super::super::setting("RUNE_NO_AUTOLAUNCH"),
        headless: rune_theme_codenomad::shell::is_headless(),
        args: &args,
        current_exe: std::env::current_exe().ok(),
    })?;
    let (out, input) = codenomad_client::bounded(1);
    let stopping = Arc::new(AtomicBool::new(false));
    let force_stop = Arc::new(AtomicBool::new(false));
    let (commands, rx) = mpsc::channel();
    let registry_stopping = stopping.clone();
    let registry_force = force_stop.clone();
    let registry_commands = commands.clone();
    let worker = std::thread::spawn(move || {
        let result = plan.and_then(|plan| {
            #[cfg(not(mobile))]
            if let BootPlan::Desktop { executable } = plan {
                let config = crate::host::LaunchConfig::desktop(executable)?;
                let state_directory = config.state_directory();
                if let Some(data_dir) = config.config_file.parent() {
                    super::record_detached_daemon(data_dir.to_path_buf(), None, None);
                }
                let detached = crate::host::detached::connect_or_start(&config, &stopping)?;
                if stopping.load(Ordering::SeqCst) {
                    return Ok(());
                }
                let cookie_pair = detached
                    .session_id
                    .as_deref()
                    .map(|sid| format!("{}={sid}", detached.cookie_name));
                super::record_detached_daemon(
                    detached.data_dir.clone(),
                    cookie_pair,
                    Some(detached.identity.clone()),
                );
                if let Some(session_id) = detached.session_id.as_deref() {
                    crate::platform::automation::http_channel::attach(
                        detached.url.clone(),
                        &detached.cookie_name,
                        session_id,
                        detached.identity.clone(),
                    );
                }
                let guard = LocalHost::detached(state_directory, detached.data_dir);
                if out.send_blocking(Ok((detached.backend, guard))).is_ok() {
                    wake();
                }
                return Ok(());
            }
            let config = match plan {
                BootPlan::Isolated(request) => {
                    let configure = if request.persistent {
                        crate::host::LaunchConfig::persistent
                    } else {
                        crate::host::LaunchConfig::trial
                    };
                    configure(request.executable, &request.root, &request.profile)?
                }
                BootPlan::Desktop { executable } => crate::host::LaunchConfig::desktop(executable)?,
            };
            let state_directory = config.state_directory();
            let controller = crate::host::Controller::default();
            let child_cancel = Arc::new(AtomicBool::new(false));
            let mut child = controller.launch_cancellable(config, &stopping, || {})?;
            if stopping.load(Ordering::SeqCst) {
                child_cancel.store(true, Ordering::SeqCst);
                drain_close_reason(&rx, &child);
                drop(rx);
                let _ = child.stop();
                return Ok(());
            }
            let backend = match child.connect() {
                Ok(backend) => backend,
                Err(err) => {
                    child_cancel.store(true, Ordering::SeqCst);
                    drain_close_reason(&rx, &child);
                    drop(rx);
                    let _ = child.stop();
                    return Err(err.into());
                }
            };
            let guard = LocalHost {
                owned: true,
                stopping: stopping.clone(),
                commands: Some(commands),
                state_directory,
                #[cfg(not(mobile))]
                attach_scope: None,
                #[cfg(not(mobile))]
                attach_hold: None,
                #[cfg(not(mobile))]
                detached_data_dir: None,
            };
            if out.send_blocking(Ok((backend, guard))).is_ok() {
                wake();
                // Dropping the UI guard only signals; shutdown waits stay on this owner worker.
                run_owner_loop(
                    &mut child,
                    &rx,
                    &force_stop,
                    #[cfg(not(mobile))]
                    false,
                    #[cfg(not(mobile))]
                    std::time::Duration::from_millis(50),
                    #[cfg(not(mobile))]
                    || false,
                    #[cfg(not(mobile))]
                    || true,
                    |child| child.has_exited(),
                    |child, detail| child.log_close_reason(&detail),
                    |child, reply| {
                        let renewed = if child_cancel.load(Ordering::SeqCst) {
                            crate::host::ManagedRenewal::Denied
                        } else {
                            child
                                .renew_managed_session(&child_cancel)
                                .unwrap_or(crate::host::ManagedRenewal::Denied)
                        };
                        let _ = reply.send_blocking(renewed);
                    },
                );
            }
            child_cancel.store(true, Ordering::SeqCst);
            drain_close_reason(&rx, &child);
            drop(rx);
            let _ = child.stop();
            Ok(())
        });
        if result.is_err() && !stopping.load(Ordering::SeqCst) {
            // Do not expose paths, auth output or process diagnostics in the UI.
            let _ = out.send_blocking(Err("rune.connect_error".into()));
            wake();
        }
    });
    workers().lock().unwrap().owners.push((
        registry_stopping,
        registry_force,
        registry_commands,
        worker,
    ));
    Some(input)
}
