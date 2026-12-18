#[cfg(not(mobile))]
use super::attach::{
    DesktopAcquisition, acquire_or_attach_desktop, attach_target_for_backend, attach_with_hold,
};
use super::{
    HostCommand, LocalHost,
    plan::{BootInputs, BootPlan, resolve_boot_plan},
    workers,
};
use crate::{backend::Backend, history::Result};
use codenomad_client::Receiver;
#[cfg(not(mobile))]
use std::path::PathBuf;
#[cfg(not(mobile))]
use std::sync::Mutex;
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
    #[cfg(not(mobile))]
    let pending_attach = super::super::launch::take_pending_attach();
    #[cfg(not(mobile))]
    let attach_scope = super::super::launch::current_attach_scope();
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
    #[cfg(not(mobile))]
    if matches!(plan, Ok(BootPlan::Desktop { .. })) {
        super::super::launch::mark_desktop_managed();
    }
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
            let is_desktop = matches!(plan, BootPlan::Desktop { .. });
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
            #[cfg(not(mobile))]
            let attach_lock = config.attach_lock().map(PathBuf::from);
            #[cfg(not(mobile))]
            if is_desktop
                && let Some(target) = pending_attach
                && let Some((backend, attached)) = attach_with_hold(
                    attach_lock.as_deref(),
                    attach_scope.as_deref(),
                    target,
                    codenomad_host_process::LaunchCoordinator::query_attach,
                )?
            {
                if out.send_blocking(Ok((backend, attached))).is_ok() {
                    wake();
                }
                return Ok(());
            }
            let state_directory = config.state_directory();
            let controller = crate::host::Controller::default();
            let child_cancel = Arc::new(AtomicBool::new(false));
            #[cfg(not(mobile))]
            let cookie_slot: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
            #[cfg(not(mobile))]
            let mut child = if is_desktop {
                if let Some(scope_ref) = attach_scope.as_deref() {
                    loop {
                        match acquire_or_attach_desktop(
                            config.startup_timeout,
                            std::time::Duration::from_secs(10),
                            std::time::Duration::from_millis(25),
                            &stopping,
                            || {
                                let mut claimed = false;
                                let renew_commands = commands.clone();
                                let renew_cancel = child_cancel.clone();
                                let renew_cookie = cookie_slot.clone();
                                let result = controller.launch_cancellable(
                                    config.clone(),
                                    &stopping,
                                    || {
                                        claimed = true;
                                        super::super::launch::claim_desktop_owner(
                                            Some(scope_ref),
                                            move || {
                                                if renew_cancel.load(Ordering::SeqCst) {
                                                    return None;
                                                }
                                                let cookie =
                                                    renew_cookie.lock().ok()?.clone()?;
                                                let (reply, receiver) =
                                                    codenomad_client::bounded(1);
                                                renew_commands
                                                    .send(HostCommand::Renew(reply))
                                                    .ok()?;
                                                match receiver.recv_blocking().ok()? {
                                                    crate::host::ManagedRenewal::Renewed(
                                                        refreshed,
                                                    ) => attach_target_for_backend(
                                                        &refreshed, &cookie,
                                                    )
                                                    .map(
                                                        codenomad_host_process::AttachState::Ready,
                                                    ),
                                                    crate::host::ManagedRenewal::Transient => Some(
                                                        codenomad_host_process::AttachState::Booting,
                                                    ),
                                                    crate::host::ManagedRenewal::Denied => None,
                                                }
                                            },
                                        );
                                    },
                                );
                                if result.is_err() && claimed {
                                    super::super::launch::release_desktop_owner();
                                }
                                result
                            },
                            || codenomad_host_process::LaunchCoordinator::query_attach(scope_ref),
                        )? {
                            DesktopAcquisition::Owned(child) => break child,
                            DesktopAcquisition::Attached(target) => {
                                if let Some((backend, attached)) = attach_with_hold(
                                    attach_lock.as_deref(),
                                    Some(scope_ref),
                                    target,
                                    codenomad_host_process::LaunchCoordinator::query_attach,
                                )? {
                                    if out.send_blocking(Ok((backend, attached))).is_ok() {
                                        wake();
                                    }
                                    return Ok(());
                                }
                            }
                        }
                    }
                } else {
                    controller.launch_cancellable(config, &stopping, || {})?
                }
            } else {
                controller.launch_cancellable(config, &stopping, || {})?
            };
            #[cfg(mobile)]
            let mut child = controller.launch_cancellable(config, &stopping, || {})?;
            if stopping.load(Ordering::SeqCst) {
                child_cancel.store(true, Ordering::SeqCst);
                drain_close_reason(&rx, &child);
                drop(rx);
                #[cfg(not(mobile))]
                if is_desktop {
                    super::super::launch::release_desktop_owner();
                }
                let _ = child.stop();
                return Ok(());
            }
            #[cfg(not(mobile))]
            if let Ok(mut slot) = cookie_slot.lock() {
                *slot = Some(child.cookie_name().to_owned());
            }
            let backend = match child.connect() {
                Ok(backend) => backend,
                Err(err) => {
                    child_cancel.store(true, Ordering::SeqCst);
                    drain_close_reason(&rx, &child);
                    drop(rx);
                    #[cfg(not(mobile))]
                    if is_desktop {
                        super::super::launch::release_desktop_owner();
                    }
                    let _ = child.stop();
                    return Err(err.into());
                }
            };
            #[cfg(not(mobile))]
            if is_desktop {
                let state = attach_target_for_backend(&backend, child.cookie_name()).map_or(
                    codenomad_host_process::AttachState::Inactive,
                    codenomad_host_process::AttachState::Ready,
                );
                super::super::launch::set_owner_attach(state);
            }
            let guard = LocalHost {
                owned: true,
                stopping: stopping.clone(),
                commands: Some(commands),
                state_directory,
                #[cfg(not(mobile))]
                attach_scope: None,
                #[cfg(not(mobile))]
                attach_hold: None,
            };
            if out.send_blocking(Ok((backend, guard))).is_ok() {
                wake();
                // Dropping the UI guard only signals; shutdown waits stay on this owner worker.
                #[cfg(not(mobile))]
                let keep_alive = is_desktop && attach_lock.is_some();
                run_owner_loop(
                    &mut child,
                    &rx,
                    &force_stop,
                    #[cfg(not(mobile))]
                    keep_alive,
                    #[cfg(not(mobile))]
                    std::time::Duration::from_millis(50),
                    #[cfg(not(mobile))]
                    || {
                        attach_lock
                            .as_deref()
                            .is_some_and(crate::host::has_attached_windows)
                    },
                    #[cfg(not(mobile))]
                    || {
                        let previous = super::super::launch::take_owner_attach_for_retire();
                        if attach_lock
                            .as_deref()
                            .is_some_and(crate::host::has_attached_windows)
                        {
                            super::super::launch::set_owner_attach(previous);
                            false
                        } else {
                            true
                        }
                    },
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
                        #[cfg(not(mobile))]
                        if is_desktop {
                            match renewed {
                                crate::host::ManagedRenewal::Renewed(ref refreshed) => {
                                    if let Some(target) =
                                        attach_target_for_backend(refreshed, child.cookie_name())
                                    {
                                        super::super::launch::set_owner_attach(
                                            codenomad_host_process::AttachState::Ready(target),
                                        );
                                    }
                                }
                                crate::host::ManagedRenewal::Denied => {
                                    super::super::launch::set_owner_attach(
                                        codenomad_host_process::AttachState::Inactive,
                                    );
                                }
                                crate::host::ManagedRenewal::Transient => {}
                            }
                        }
                        let _ = reply.send_blocking(renewed);
                    },
                );
            }
            child_cancel.store(true, Ordering::SeqCst);
            drain_close_reason(&rx, &child);
            drop(rx);
            #[cfg(not(mobile))]
            if is_desktop {
                super::super::launch::release_desktop_owner();
            }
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
