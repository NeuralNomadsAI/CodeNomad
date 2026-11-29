//! Explicit isolated local-server bootstrap; one worker owns process start through shutdown.
use crate::{backend::Backend, history::Result};
use codenomad_client::Receiver;
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::JoinHandle,
};

enum HostCommand {
    Stop,
    Renew(codenomad_client::Sender<crate::host::ManagedRenewal>),
}

#[derive(Default)]
struct Workers(Vec<(Arc<AtomicBool>, mpsc::Sender<HostCommand>, JoinHandle<()>)>);
impl Workers {
    fn finish(self) {
        for (stopping, commands, _) in &self.0 {
            stopping.store(true, Ordering::SeqCst);
            let _ = commands.send(HostCommand::Stop);
        }
        for (_, _, worker) in self.0 {
            let _ = worker.join();
        }
    }
}
fn workers() -> &'static Mutex<Workers> {
    static WORKERS: OnceLock<Mutex<Workers>> = OnceLock::new();
    WORKERS.get_or_init(|| Mutex::new(Workers::default()))
}
pub fn finish() {
    let pending = std::mem::take(&mut *workers().lock().unwrap());
    pending.finish();
}

#[derive(Debug)]
pub struct LocalHost {
    owned: bool,
    stopping: Arc<AtomicBool>,
    commands: Option<mpsc::Sender<HostCommand>>,
    state_directory: Option<PathBuf>,
    #[cfg(not(target_os = "android"))]
    attach_scope: Option<String>,
}
impl LocalHost {
    pub fn is_owned(&self) -> bool {
        self.owned
    }
    pub fn state_directory(&self) -> Option<PathBuf> {
        self.state_directory.clone()
    }
    #[cfg(not(target_os = "android"))]
    pub(crate) fn attached(scope_id: Option<String>) -> Self {
        Self {
            owned: false,
            stopping: Arc::new(AtomicBool::new(false)),
            commands: None,
            state_directory: None,
            attach_scope: scope_id,
        }
    }
    pub fn renew_managed_session(&self) -> Option<Receiver<crate::host::ManagedRenewal>> {
        if self.stopping.load(Ordering::SeqCst) {
            return None;
        }
        if let Some(commands) = &self.commands {
            let (reply, receiver) = codenomad_client::bounded(1);
            return commands
                .send(HostCommand::Renew(reply))
                .ok()
                .map(|()| receiver);
        }
        #[cfg(not(target_os = "android"))]
        if let Some(scope) = self.attach_scope.clone() {
            let (reply, receiver) = codenomad_client::bounded(1);
            let _ = std::thread::Builder::new()
                .name("codenomad-attach-renew".into())
                .spawn(move || {
                    let outcome =
                        match codenomad_host_process::LaunchCoordinator::query_attach(&scope) {
                            codenomad_host_process::AttachProbe::Ready(target) => {
                                match connect_attach_target(&target) {
                                    Ok(backend) => crate::host::ManagedRenewal::Renewed(backend),
                                    Err(_) => crate::host::ManagedRenewal::Denied,
                                }
                            }
                            codenomad_host_process::AttachProbe::Wait => {
                                crate::host::ManagedRenewal::Transient
                            }
                            codenomad_host_process::AttachProbe::None => {
                                crate::host::ManagedRenewal::Denied
                            }
                        };
                    let _ = reply.send_blocking(outcome);
                });
            return Some(receiver);
        }
        None
    }
    #[cfg(test)]
    pub(crate) fn fixture(
        handler: impl FnMut() -> crate::host::ManagedRenewal + Send + 'static,
    ) -> Self {
        let (commands, rx) = mpsc::channel();
        let stopping = Arc::new(AtomicBool::new(false));
        let mut handler = handler;
        std::thread::spawn(move || {
            while let Ok(command) = rx.recv() {
                match command {
                    HostCommand::Stop => break,
                    HostCommand::Renew(reply) => {
                        let _ = reply.send_blocking(handler());
                    }
                }
            }
        });
        Self {
            owned: true,
            stopping,
            commands: Some(commands),
            state_directory: None,
            #[cfg(not(target_os = "android"))]
            attach_scope: None,
        }
    }
    #[cfg(test)]
    pub(crate) fn with_state_directory(mut self, directory: PathBuf) -> Self {
        self.state_directory = Some(directory);
        self
    }
}
impl Drop for LocalHost {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::SeqCst);
        if let Some(commands) = &self.commands {
            let _ = commands.send(HostCommand::Stop);
        }
    }
}
struct Request {
    executable: PathBuf,
    root: PathBuf,
    profile: String,
    persistent: bool,
}
impl Request {
    fn parse(
        executable: Option<String>,
        root: Option<String>,
        profile: Option<String>,
        persistent: Option<String>,
    ) -> Option<Result<Self>> {
        if executable.is_none() && root.is_none() && persistent.is_none() {
            return None;
        }
        Some((|| {
            let executable = PathBuf::from(executable.ok_or("missing local server executable")?);
            let root = PathBuf::from(root.ok_or("missing isolated host root")?);
            let profile = crate::host::profile_name(&profile.ok_or("missing trial profile")?)?;
            let persistent = match persistent.as_deref() {
                None | Some("false") => false,
                Some("true") => true,
                _ => return Err("invalid persistent host setting".into()),
            };
            if !executable.is_absolute() || !root.is_absolute() || !profile.starts_with("trial-") {
                return Err("invalid isolated launch settings".into());
            }
            if !executable.is_file() || (!persistent && root.exists()) {
                return Err("local server or isolated root unavailable".into());
            }
            Ok(Self {
                executable,
                root,
                profile,
                persistent,
            })
        })())
    }
}
enum BootPlan {
    Isolated(Request),
    Desktop { executable: PathBuf },
}

struct BootInputs<'a> {
    backend: Option<String>,
    server_bin: Option<String>,
    host_root: Option<String>,
    profile: Option<String>,
    persistent: Option<String>,
    no_autolaunch: Option<String>,
    headless: bool,
    args: &'a [String],
    current_exe: Option<PathBuf>,
}

fn autolaunch_disabled(no_autolaunch: Option<&str>, headless: bool, args: &[String]) -> bool {
    if headless {
        return true;
    }
    if no_autolaunch.is_some_and(|raw| {
        matches!(
            raw.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes"
        )
    }) {
        return true;
    }
    args.iter().any(|arg| {
        arg == "--snap"
            || arg.starts_with("--snap=")
            || arg == "--tree"
            || arg.starts_with("--tree=")
            || arg == "--scene"
            || arg.starts_with("--scene=")
            || arg == "--test-support-info"
            || arg.starts_with("--gallery-")
            || arg.starts_with("--probe-")
    })
}

fn resolve_boot_plan(inputs: BootInputs<'_>) -> Option<Result<BootPlan>> {
    if inputs.backend.is_some() {
        return None;
    }
    if let Some(request) = Request::parse(
        inputs.server_bin,
        inputs.host_root,
        inputs.profile,
        inputs.persistent,
    ) {
        return Some(request.map(BootPlan::Isolated));
    }
    if autolaunch_disabled(
        inputs.no_autolaunch.as_deref(),
        inputs.headless,
        inputs.args,
    ) {
        return None;
    }
    let current_exe = inputs.current_exe?;
    let executable = crate::host::discover_sibling_server(&current_exe)?;
    Some(Ok(BootPlan::Desktop { executable }))
}

#[cfg(not(target_os = "android"))]
fn connect_attach_target(
    target: &codenomad_host_process::AttachTarget,
) -> std::io::Result<Backend> {
    if !target.is_valid() || !crate::host::loopback_url(&target.url) {
        return Err(std::io::Error::other("Invalid local attach target"));
    }
    let backend = if target.cookie_name.is_empty() && target.session_id.is_empty() {
        Backend::unauthenticated(&target.url)
    } else {
        Backend::connect_with_session_cookie(&target.url, &target.cookie_name, &target.session_id)
    }
    .map_err(|_| std::io::Error::other("Attached local connection failed"))?;
    Ok(backend)
}

#[cfg(not(target_os = "android"))]
fn attach_target_for_backend(
    backend: &Backend,
    cookie_name: &str,
) -> Option<codenomad_host_process::AttachTarget> {
    if !crate::host::loopback_url(&backend.base) {
        return None;
    }
    let (cookie_name, session_id) = match backend.session_cookie(cookie_name) {
        Some(session_id) => (cookie_name.to_owned(), session_id),
        None => (String::new(), String::new()),
    };
    let target = codenomad_host_process::AttachTarget {
        url: backend.base.clone(),
        cookie_name,
        session_id,
    };
    target.is_valid().then_some(target)
}

#[cfg(not(target_os = "android"))]
enum DesktopAcquisition<T> {
    Owned(T),
    Attached(codenomad_host_process::AttachTarget),
}

#[cfg(not(target_os = "android"))]
fn acquire_or_attach_desktop<T>(
    wait_timeout: std::time::Duration,
    idle_timeout: std::time::Duration,
    poll_interval: std::time::Duration,
    mut try_launch: impl FnMut() -> std::io::Result<T>,
    mut query_attach: impl FnMut() -> codenomad_host_process::AttachProbe,
) -> std::io::Result<DesktopAcquisition<T>> {
    let first_err = match try_launch() {
        Ok(owned) => return Ok(DesktopAcquisition::Owned(owned)),
        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => err,
        Err(err) => return Err(err),
    };
    let wait_deadline = std::time::Instant::now() + wait_timeout;
    let idle_limit = idle_timeout.min(wait_timeout);
    let mut none_since: Option<std::time::Instant> = None;
    loop {
        match query_attach() {
            codenomad_host_process::AttachProbe::Ready(target) => {
                return Ok(DesktopAcquisition::Attached(target));
            }
            codenomad_host_process::AttachProbe::Wait => {
                none_since = None;
            }
            codenomad_host_process::AttachProbe::None => {
                match try_launch() {
                    Ok(owned) => return Ok(DesktopAcquisition::Owned(owned)),
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(err) => return Err(err),
                }
                let now = std::time::Instant::now();
                let since = *none_since.get_or_insert(now);
                if now.duration_since(since) >= idle_limit {
                    return Err(first_err);
                }
            }
        }
        if std::time::Instant::now() >= wait_deadline {
            return Err(first_err);
        }
        std::thread::sleep(poll_interval);
    }
}

pub fn start(wake: rune::Waker) -> Option<Receiver<Result<(Backend, LocalHost)>>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(not(target_os = "android"))]
    let pending_attach = super::launch::take_pending_attach();
    #[cfg(not(target_os = "android"))]
    let attach_scope = super::launch::current_attach_scope();
    let plan = resolve_boot_plan(BootInputs {
        backend: super::setting("RUNE_BACKEND"),
        server_bin: super::setting("RUNE_SERVER_BIN"),
        host_root: super::setting("RUNE_HOST_ROOT"),
        profile: super::setting("CODENOMAD_PROFILE"),
        persistent: super::setting("RUNE_HOST_PERSISTENT"),
        no_autolaunch: super::setting("RUNE_NO_AUTOLAUNCH"),
        headless: rune_theme_codenomad::shell::is_headless(),
        args: &args,
        current_exe: std::env::current_exe().ok(),
    })?;
    #[cfg(not(target_os = "android"))]
    if matches!(plan, Ok(BootPlan::Desktop { .. })) {
        super::launch::mark_desktop_managed();
    }
    let (out, input) = codenomad_client::bounded(1);
    let stopping = Arc::new(AtomicBool::new(false));
    let (commands, rx) = mpsc::channel();
    let registry_stopping = stopping.clone();
    let registry_commands = commands.clone();
    let worker = std::thread::spawn(move || {
        let result = plan.and_then(|plan| {
            #[cfg(not(target_os = "android"))]
            let is_desktop = matches!(plan, BootPlan::Desktop { .. });
            #[cfg(not(target_os = "android"))]
            if is_desktop && let Some(target) = pending_attach {
                let backend = connect_attach_target(&target)?;
                if out
                    .send_blocking(Ok((backend, LocalHost::attached(attach_scope))))
                    .is_ok()
                {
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
            #[cfg(not(target_os = "android"))]
            let mut child = if is_desktop {
                if let Some(scope_ref) = attach_scope.as_deref() {
                    match acquire_or_attach_desktop(
                        config.startup_timeout,
                        std::time::Duration::from_secs(10),
                        std::time::Duration::from_millis(25),
                        || {
                            let mut claimed = false;
                            let result = controller.launch_with_lease_hook(config.clone(), || {
                                claimed = true;
                                super::launch::claim_desktop_owner(Some(scope_ref));
                            });
                            if result.is_err() && claimed {
                                super::launch::release_desktop_owner();
                            }
                            result
                        },
                        || codenomad_host_process::LaunchCoordinator::query_attach(scope_ref),
                    )? {
                        DesktopAcquisition::Owned(child) => child,
                        DesktopAcquisition::Attached(target) => {
                            let backend = connect_attach_target(&target)?;
                            if out
                                .send_blocking(Ok((backend, LocalHost::attached(attach_scope))))
                                .is_ok()
                            {
                                wake();
                            }
                            return Ok(());
                        }
                    }
                } else {
                    controller.launch(config)?
                }
            } else {
                controller.launch(config)?
            };
            #[cfg(target_os = "android")]
            let mut child = controller.launch(config)?;
            let backend = match child.connect() {
                Ok(backend) => backend,
                Err(err) => {
                    #[cfg(not(target_os = "android"))]
                    if is_desktop {
                        super::launch::release_desktop_owner();
                    }
                    let _ = child.stop();
                    return Err(err.into());
                }
            };
            #[cfg(not(target_os = "android"))]
            if is_desktop {
                let state = attach_target_for_backend(&backend, child.cookie_name()).map_or(
                    codenomad_host_process::AttachState::Inactive,
                    codenomad_host_process::AttachState::Ready,
                );
                super::launch::set_owner_attach(state);
            }
            let guard = LocalHost {
                owned: true,
                stopping: stopping.clone(),
                commands: Some(commands),
                state_directory,
                #[cfg(not(target_os = "android"))]
                attach_scope: None,
            };
            if out.send_blocking(Ok((backend, guard))).is_ok() {
                wake();
                // Dropping the UI guard only signals; shutdown waits stay on this owner worker.
                while let Ok(command) = rx.recv() {
                    match command {
                        HostCommand::Stop => break,
                        HostCommand::Renew(reply) => {
                            let renewed = if stopping.load(Ordering::SeqCst) {
                                crate::host::ManagedRenewal::Denied
                            } else {
                                child
                                    .renew_managed_session(&stopping)
                                    .unwrap_or(crate::host::ManagedRenewal::Denied)
                            };
                            #[cfg(not(target_os = "android"))]
                            if is_desktop
                                && let crate::host::ManagedRenewal::Renewed(ref refreshed) = renewed
                                && let Some(target) =
                                    attach_target_for_backend(refreshed, child.cookie_name())
                            {
                                super::launch::set_owner_attach(
                                    codenomad_host_process::AttachState::Ready(target),
                                );
                            }
                            let _ = reply.send_blocking(renewed);
                        }
                    }
                }
            }
            #[cfg(not(target_os = "android"))]
            if is_desktop {
                super::launch::release_desktop_owner();
            }
            let _ = child.stop();
            Ok(())
        });
        if result.is_err() {
            // Do not expose paths, auth output or process diagnostics in the UI.
            let _ = out.send_blocking(Err("rune.connect_error".into()));
            wake();
        }
    });
    workers()
        .lock()
        .unwrap()
        .0
        .push((registry_stopping, registry_commands, worker));
    Some(input)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_mode_requires_complete_absolute_isolated_inputs() {
        assert!(Request::parse(None, None, None, None).is_none());
        assert!(
            Request::parse(Some("server".into()), None, None, None)
                .unwrap()
                .is_err()
        );
        for profile in ["default", "trial-../escape", "trial-/escape"] {
            assert!(
                Request::parse(
                    Some("relative".into()),
                    Some("relative".into()),
                    Some(profile.into()),
                    None
                )
                .unwrap()
                .is_err()
            );
        }
        let executable = std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let existing = env!("CARGO_MANIFEST_DIR").to_string();
        assert!(
            Request::parse(
                Some(executable),
                Some(existing),
                Some("trial-fixture".into()),
                None
            )
            .unwrap()
            .is_err(),
            "an existing directory must never become a trial root"
        );
    }
    #[test]
    fn releasing_ui_ownership_signals_the_worker() {
        let (commands, owner) = mpsc::channel();
        let stopping = Arc::new(AtomicBool::new(false));
        drop(LocalHost {
            owned: true,
            stopping: stopping.clone(),
            commands: Some(commands),
            state_directory: None,
            #[cfg(not(target_os = "android"))]
            attach_scope: None,
        });
        assert!(stopping.load(Ordering::SeqCst));
        assert!(matches!(owner.try_recv(), Ok(HostCommand::Stop)));
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn attached_local_host_connects_valid_loopback_targets_and_rejects_foreign_urls() {
        let target = codenomad_host_process::AttachTarget {
            url: "http://127.0.0.1:45123/".into(),
            cookie_name: "codenomad_session_1".into(),
            session_id: "sess_abc1234567890".into(),
        };
        let backend = connect_attach_target(&target).expect("valid loopback attach connects");
        assert_eq!(backend.base, "http://127.0.0.1:45123/");
        assert_eq!(
            backend.session_cookie("codenomad_session_1").as_deref(),
            Some("sess_abc1234567890")
        );
        let round_trip =
            attach_target_for_backend(&backend, "codenomad_session_1").expect("round-trip target");
        assert_eq!(round_trip, target);

        let attached = LocalHost::attached(None);
        assert!(!attached.is_owned());
        assert!(attached.state_directory().is_none());

        for bad_url in [
            "https://127.0.0.1:45123/",
            "http://example.com:45123/",
            "http://127.0.0.1:45123/sub",
        ] {
            let bad = codenomad_host_process::AttachTarget {
                url: bad_url.into(),
                cookie_name: "c".into(),
                session_id: "s".into(),
            };
            assert!(connect_attach_target(&bad).is_err(), "{bad_url}");
        }
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn concurrent_double_click_waits_through_none_and_wait_until_owner_publishes_or_exits() {
        use codenomad_host_process::{AttachProbe, AttachTarget};
        let target = AttachTarget {
            url: "http://127.0.0.1:46000/".into(),
            cookie_name: "codenomad_session_9".into(),
            session_id: "sess_race_ok".into(),
        };

        // Case 1: Owner holds DesktopLease before its coordinator binds (None -> None -> Wait -> Ready).
        let mut probe_step = 0usize;
        let expected = target.clone();
        let outcome = acquire_or_attach_desktop::<()>(
            std::time::Duration::from_secs(2),
            std::time::Duration::from_secs(1),
            std::time::Duration::from_millis(5),
            || Err(std::io::Error::new(std::io::ErrorKind::WouldBlock, "busy")),
            || {
                probe_step += 1;
                match probe_step {
                    1 | 2 => AttachProbe::None,
                    3 => AttachProbe::Wait,
                    _ => AttachProbe::Ready(expected.clone()),
                }
            },
        )
        .expect("must attach once owner publishes");
        assert!(matches!(outcome, DesktopAcquisition::Attached(t) if t == target));
        assert_eq!(probe_step, 4);

        // Case 2: Owner exits mid-boot while lease frees -> second process takes ownership cleanly.
        let mut launch_attempts = 0usize;
        let takeover = acquire_or_attach_desktop::<&'static str>(
            std::time::Duration::from_secs(2),
            std::time::Duration::from_secs(1),
            std::time::Duration::from_millis(5),
            || {
                launch_attempts += 1;
                if launch_attempts < 3 {
                    Err(std::io::Error::new(std::io::ErrorKind::WouldBlock, "busy"))
                } else {
                    Ok("owner")
                }
            },
            || AttachProbe::None,
        )
        .expect("must acquire lease once departing owner releases it");
        assert!(matches!(takeover, DesktopAcquisition::Owned("owner")));
        assert_eq!(launch_attempts, 3);

        // Case 3: Active booting owner (`Wait`) keeps waiting beyond `idle_timeout` up to `wait_timeout`.
        let mut slow_step = 0usize;
        let expected = target.clone();
        let slow_attach = acquire_or_attach_desktop::<()>(
            std::time::Duration::from_secs(2),
            std::time::Duration::from_millis(15),
            std::time::Duration::from_millis(10),
            || Err(std::io::Error::new(std::io::ErrorKind::WouldBlock, "busy")),
            || {
                slow_step += 1;
                if slow_step < 5 {
                    AttachProbe::Wait
                } else {
                    AttachProbe::Ready(expected.clone())
                }
            },
        )
        .expect("slow booting owner must stay within wait_timeout");
        assert!(matches!(slow_attach, DesktopAcquisition::Attached(t) if t == target));
        assert_eq!(slow_step, 5);

        // Case 4: Unresponsive foreign lock holder (`None` only) times out at `idle_timeout`.
        let idle_err = acquire_or_attach_desktop::<()>(
            std::time::Duration::from_secs(2),
            std::time::Duration::from_millis(20),
            std::time::Duration::from_millis(5),
            || Err(std::io::Error::new(std::io::ErrorKind::WouldBlock, "busy")),
            || AttachProbe::None,
        )
        .err()
        .expect("continuous None must fail at idle_timeout");
        assert_eq!(idle_err.kind(), std::io::ErrorKind::WouldBlock);
    }
    #[test]
    fn persistent_setting_requires_explicit_true_and_complete_inputs() {
        let executable = std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let root = env!("CARGO_MANIFEST_DIR").to_string();
        for value in ["1", "yes", ""] {
            assert!(
                Request::parse(
                    Some(executable.clone()),
                    Some(root.clone()),
                    Some("trial-fixture".into()),
                    Some(value.into())
                )
                .unwrap()
                .is_err()
            );
        }
        let request = Request::parse(
            Some(executable),
            Some(root),
            Some("trial-fixture".into()),
            Some("true".into()),
        )
        .unwrap()
        .unwrap();
        assert!(request.persistent);
        assert!(
            Request::parse(None, None, None, Some("true".into()))
                .unwrap()
                .is_err()
        );
    }
    #[test]
    fn final_shutdown_waits_for_owned_worker_completion() {
        let stopping = Arc::new(AtomicBool::new(false));
        let (commands, stop) = mpsc::channel();
        let (done, result) = mpsc::sync_channel(1);
        let worker = std::thread::spawn(move || {
            assert!(matches!(stop.recv(), Ok(HostCommand::Stop)));
            done.send(()).unwrap();
        });
        Workers(vec![(stopping, commands, worker)]).finish();
        assert_eq!(result.try_recv(), Ok(()));
    }

    #[test]
    fn autonomous_launch_discovers_sibling_and_respects_all_opt_out_guards() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/host-tests")
            .join(format!(
                "boot-sibling-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
        std::fs::create_dir_all(&dir).unwrap();
        let fake_exe = dir.join(if cfg!(windows) {
            "codenomad-rune.exe"
        } else {
            "codenomad-rune"
        });
        std::fs::write(&fake_exe, b"rune").unwrap();

        fn make_inputs<'a>(fake_exe: &std::path::Path, args: &'a [String]) -> BootInputs<'a> {
            BootInputs {
                backend: None,
                server_bin: None,
                host_root: None,
                profile: None,
                persistent: None,
                no_autolaunch: None,
                headless: false,
                args,
                current_exe: Some(fake_exe.to_path_buf()),
            }
        }

        // 1. Absent sibling server -> None (manual Connect screen).
        assert!(resolve_boot_plan(make_inputs(&fake_exe, &[])).is_none());

        // 2. Directory named like the server binary -> ignored.
        let sibling = dir.join(if cfg!(windows) {
            "codenomad-rs.exe"
        } else {
            "codenomad-rs"
        });
        std::fs::create_dir(&sibling).unwrap();
        assert!(resolve_boot_plan(make_inputs(&fake_exe, &[])).is_none());
        std::fs::remove_dir(&sibling).unwrap();

        // 3. Symlink pointing outside exe dir -> ignored on Unix.
        #[cfg(unix)]
        {
            let outside = dir.join("outside.bin");
            std::fs::write(&outside, b"outside").unwrap();
            std::os::unix::fs::symlink(&outside, &sibling).unwrap();
            assert!(resolve_boot_plan(make_inputs(&fake_exe, &[])).is_none());
            std::fs::remove_file(&sibling).unwrap();
            std::fs::remove_file(&outside).unwrap();
        }

        // 4. Plain regular sibling file -> BootPlan::Desktop with exact path.
        std::fs::write(&sibling, b"server").unwrap();
        match resolve_boot_plan(make_inputs(&fake_exe, &[])) {
            Some(Ok(BootPlan::Desktop { executable })) => assert_eq!(executable, sibling),
            other => panic!("expected BootPlan::Desktop, got {}", other.is_some()),
        }

        // 5. Explicit RUNE_BACKEND suppresses autonomous launch.
        let mut with_backend = make_inputs(&fake_exe, &[]);
        with_backend.backend = Some("http://127.0.0.1:9899/".into());
        assert!(resolve_boot_plan(with_backend).is_none());

        // 6. Explicit RUNE_NO_AUTOLAUNCH opt-out suppresses autonomous launch.
        for val in ["1", "true", "YES"] {
            let mut opt_out = make_inputs(&fake_exe, &[]);
            opt_out.no_autolaunch = Some(val.into());
            assert!(resolve_boot_plan(opt_out).is_none(), "{val}");
        }

        // 7. Headless and qualification/offscreen CLI flags suppress autonomous launch.
        let mut headless = make_inputs(&fake_exe, &[]);
        headless.headless = true;
        assert!(resolve_boot_plan(headless).is_none());
        for flag in [
            "--snap",
            "--snap=out.png",
            "--tree",
            "--tree=out.json",
            "--scene",
            "--scene=synthetic",
            "--test-support-info",
            "--gallery-shell",
            "--probe-window-restore",
        ] {
            let args = vec![flag.to_owned()];
            assert!(
                resolve_boot_plan(make_inputs(&fake_exe, &args)).is_none(),
                "{flag}"
            );
        }

        // 8. Explicit trial inputs still route to BootPlan::Isolated, never Desktop.
        let trial_root = dir.join("fresh-trial-root");
        let isolated = resolve_boot_plan(BootInputs {
            backend: None,
            server_bin: Some(sibling.to_string_lossy().into_owned()),
            host_root: Some(trial_root.to_string_lossy().into_owned()),
            profile: Some("trial-keep-contract".into()),
            persistent: None,
            no_autolaunch: None,
            headless: false,
            args: &[],
            current_exe: Some(fake_exe),
        });
        assert!(matches!(isolated, Some(Ok(BootPlan::Isolated(_)))));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
