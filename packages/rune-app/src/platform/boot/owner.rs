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

pub(super) fn run_owner_loop<C>(
    ctx: &mut C,
    rx: &mpsc::Receiver<HostCommand>,
    mut on_close_reason: impl FnMut(&mut C, String),
    mut on_renew: impl FnMut(&mut C, codenomad_client::Sender<crate::host::ManagedRenewal>),
) {
    while let Ok(command) = rx.recv() {
        match command {
            HostCommand::CloseReason(detail) => on_close_reason(ctx, detail),
            HostCommand::Renew(reply) => on_renew(ctx, reply),
            HostCommand::Stop => break,
        }
    }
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
    let (commands, rx) = mpsc::channel();
    let registry_stopping = stopping.clone();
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
                let guard = LocalHost::detached(
                    state_directory,
                    config,
                    detached.data_dir,
                    detached.start_id,
                    wake.clone(),
                );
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
                stopping: stopping.clone(),
                commands: Some(commands),
                state_directory,
                signals: Arc::default(),
                #[cfg(not(mobile))]
                reattach: None,
            };
            if out.send_blocking(Ok((backend, guard))).is_ok() {
                wake();
                // Dropping the UI guard only signals; shutdown waits stay on this owner worker.
                run_owner_loop(
                    &mut child,
                    &rx,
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
    workers()
        .lock()
        .unwrap()
        .owners
        .push((registry_stopping, registry_commands, worker));
    Some(input)
}
