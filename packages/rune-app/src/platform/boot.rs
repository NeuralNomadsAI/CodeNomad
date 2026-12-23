//! Explicit isolated local-server bootstrap; one worker owns process start through shutdown.
#[cfg(not(mobile))]
#[allow(dead_code)]
mod attach;
mod owner;
mod plan;
#[cfg(test)]
mod tests;

pub use owner::start;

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

#[cfg(not(mobile))]
struct DetachedDaemonHandle {
    data_dir: PathBuf,
    cookie_pair: Option<String>,
    identity: Option<crate::platform::automation::HostIdentity>,
}

#[cfg(not(mobile))]
fn detached_daemon_slot() -> &'static Mutex<Option<DetachedDaemonHandle>> {
    static SLOT: OnceLock<Mutex<Option<DetachedDaemonHandle>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

#[cfg(not(mobile))]
static SHUTDOWN_DAEMON_ON_EXIT: AtomicBool = AtomicBool::new(false);

#[cfg(not(mobile))]
static SHUTDOWN_OVERRIDE_COOKIE: OnceLock<Mutex<Option<String>>> = OnceLock::new();

#[cfg(not(mobile))]
pub(super) fn record_detached_daemon(
    data_dir: PathBuf,
    cookie_pair: Option<String>,
    identity: Option<crate::platform::automation::HostIdentity>,
) {
    if let Ok(mut slot) = detached_daemon_slot().lock() {
        *slot = Some(DetachedDaemonHandle {
            data_dir,
            cookie_pair,
            identity,
        });
    }
}

#[cfg(not(mobile))]
fn update_detached_session(
    data_dir: &std::path::Path,
    url: String,
    cookie_name: &str,
    session_id: &str,
) {
    let cookie_pair = format!("{cookie_name}={session_id}");
    let identity = detached_daemon_slot().lock().ok().and_then(|mut slot| {
        let handle = slot.as_mut()?;
        if handle.data_dir != data_dir {
            return None;
        }
        handle.cookie_pair = Some(cookie_pair);
        handle.identity.clone()
    });
    if let Some(identity) = identity {
        crate::platform::automation::http_channel::attach(url, cookie_name, session_id, identity);
    }
}

#[cfg(not(mobile))]
pub(super) fn request_daemon_shutdown_on_exit(session_cookie: Option<String>) {
    if let Some(cookie) = session_cookie.filter(|c| !c.is_empty())
        && let Ok(mut slot) = SHUTDOWN_OVERRIDE_COOKIE
            .get_or_init(|| Mutex::new(None))
            .lock()
    {
        *slot = Some(cookie);
    }
    SHUTDOWN_DAEMON_ON_EXIT.store(true, Ordering::Release);
}

enum HostCommand {
    CloseReason(String),
    Stop { force: bool },
    Renew(codenomad_client::Sender<crate::host::ManagedRenewal>),
}

type OwnerWorker = (
    Arc<AtomicBool>,
    Arc<AtomicBool>,
    mpsc::Sender<HostCommand>,
    JoinHandle<()>,
);

#[derive(Default)]
struct Workers {
    owners: Vec<OwnerWorker>,
    #[cfg(not(mobile))]
    attach_holds: Vec<Arc<Mutex<Option<crate::host::AttachHold>>>>,
}
impl Workers {
    fn finish(self, force: bool) {
        #[cfg(not(mobile))]
        for hold in self.attach_holds {
            if let Ok(mut slot) = hold.lock() {
                *slot = None;
            }
        }
        for (stopping, force_stop, commands, _) in &self.owners {
            if force {
                force_stop.store(true, Ordering::SeqCst);
            }
            stopping.store(true, Ordering::SeqCst);
            let _ = commands.send(HostCommand::Stop { force });
        }
        for (_, _, _, worker) in self.owners {
            let _ = worker.join();
        }
    }
}
fn workers() -> &'static Mutex<Workers> {
    static WORKERS: OnceLock<Mutex<Workers>> = OnceLock::new();
    WORKERS.get_or_init(|| Mutex::new(Workers::default()))
}
pub(super) fn record_close_reason(detail: &str) {
    if let Ok(workers) = workers().lock() {
        for (_, _, commands, _) in &workers.owners {
            let _ = commands.send(HostCommand::CloseReason(detail.to_owned()));
        }
    }
}
pub fn finish() {
    let pending = std::mem::take(&mut *workers().lock().unwrap());
    #[cfg(not(mobile))]
    let force = super::updater::has_pending_install() || super::automation::has_pending_relaunch();
    #[cfg(mobile)]
    let force = false;
    pending.finish(force);
    #[cfg(not(mobile))]
    if SHUTDOWN_DAEMON_ON_EXIT.swap(false, Ordering::AcqRel) {
        let override_cookie = SHUTDOWN_OVERRIDE_COOKIE
            .get_or_init(|| Mutex::new(None))
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        let handle = detached_daemon_slot()
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        if let Some(handle) = handle {
            let cookie = override_cookie.or(handle.cookie_pair);
            let _ = crate::host::runtime::request_graceful_shutdown_with_cookie(
                &handle.data_dir,
                cookie.as_deref(),
                std::time::Duration::from_secs(5),
            );
        }
    }
}

#[derive(Debug)]
pub struct LocalHost {
    owned: bool,
    stopping: Arc<AtomicBool>,
    commands: Option<mpsc::Sender<HostCommand>>,
    state_directory: Option<PathBuf>,
    #[cfg(not(mobile))]
    attach_scope: Option<String>,
    #[cfg(not(mobile))]
    attach_hold: Option<Arc<Mutex<Option<crate::host::AttachHold>>>>,
    #[cfg(not(mobile))]
    detached_data_dir: Option<PathBuf>,
}
impl LocalHost {
    pub fn is_owned(&self) -> bool {
        self.owned
    }
    pub fn state_directory(&self) -> Option<PathBuf> {
        self.state_directory.clone()
    }
    #[cfg(not(mobile))]
    pub(super) fn detached(state_directory: Option<PathBuf>, data_dir: PathBuf) -> Self {
        Self {
            owned: true,
            stopping: Arc::new(AtomicBool::new(false)),
            commands: None,
            state_directory,
            attach_scope: None,
            attach_hold: None,
            detached_data_dir: Some(data_dir),
        }
    }
    #[cfg(all(test, not(mobile)))]
    pub(crate) fn attached(scope_id: Option<String>) -> Self {
        Self::attached_with_hold(scope_id, None)
    }
    #[cfg(not(mobile))]
    #[allow(dead_code)]
    fn attached_with_hold(
        scope_id: Option<String>,
        attach_hold: Option<Arc<Mutex<Option<crate::host::AttachHold>>>>,
    ) -> Self {
        Self {
            owned: false,
            stopping: Arc::new(AtomicBool::new(false)),
            commands: None,
            state_directory: None,
            attach_scope: scope_id,
            attach_hold,
            detached_data_dir: None,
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
        #[cfg(not(mobile))]
        if let Some(data_dir) = self.detached_data_dir.clone() {
            let (reply, receiver) = codenomad_client::bounded(1);
            let _ = std::thread::Builder::new()
                .name("codenomad-detached-renew".into())
                .spawn(move || {
                    let (outcome, session) = crate::host::detached::renew_session(&data_dir);
                    if let Some(session) = session {
                        update_detached_session(
                            &data_dir,
                            session.url,
                            &session.cookie_name,
                            &session.session_id,
                        );
                    }
                    let _ = reply.send_blocking(outcome);
                });
            return Some(receiver);
        }
        #[cfg(not(mobile))]
        if let Some(scope) = self.attach_scope.clone() {
            let (reply, receiver) = codenomad_client::bounded(1);
            let _ = std::thread::Builder::new()
                .name("codenomad-attach-renew".into())
                .spawn(move || {
                    let outcome =
                        match codenomad_host_process::LaunchCoordinator::request_renew(&scope) {
                            codenomad_host_process::AttachProbe::Ready(target) => {
                                match attach::connect_attach_target(&target) {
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
                    HostCommand::CloseReason(_) => {}
                    HostCommand::Stop { .. } => break,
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
            #[cfg(not(mobile))]
            attach_scope: None,
            #[cfg(not(mobile))]
            attach_hold: None,
            #[cfg(not(mobile))]
            detached_data_dir: None,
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
            let _ = commands.send(HostCommand::Stop { force: false });
        }
        #[cfg(not(mobile))]
        if let Some(hold) = self.attach_hold.take()
            && let Ok(mut slot) = hold.lock()
        {
            *slot = None;
        }
    }
}
