//! Explicit isolated local-server bootstrap; one worker owns process start through shutdown.
mod owner;
mod plan;
#[cfg(test)]
mod tests;

pub use owner::start;

use codenomad_client::Receiver;
#[cfg(not(mobile))]
use std::time::{Duration, Instant};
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

/// Renewals with the local server under way, each with its window's stop flag.
#[cfg(not(mobile))]
fn renewals() -> &'static Mutex<Vec<(Arc<AtomicBool>, JoinHandle<()>)>> {
    static RENEWALS: Mutex<Vec<(Arc<AtomicBool>, JoinHandle<()>)>> = Mutex::new(Vec::new());
    &RENEWALS
}

/// Run before this window gives up its place among the open ones: nothing more is started, and a
/// server it is starting gets to publish itself, so that Quit Completely, here or in another
/// window, finds it, or is ended (`detached::rejoin`). Bounded under the 15 s a quitting window
/// waits for the others.
#[cfg(not(mobile))]
pub(super) fn settle_server_starts() {
    let Ok(pending) = renewals().lock().map(|mut list| std::mem::take(&mut *list)) else {
        return;
    };
    for (stopping, _) in &pending {
        stopping.store(true, Ordering::SeqCst);
    }
    let deadline = Instant::now() + Duration::from_secs(12);
    while Instant::now() < deadline && pending.iter().any(|(_, worker)| !worker.is_finished()) {
        std::thread::sleep(Duration::from_millis(25));
    }
}

enum HostCommand {
    CloseReason(String),
    Stop,
    Renew(codenomad_client::Sender<crate::host::ManagedRenewal>),
}

type OwnerWorker = (Arc<AtomicBool>, mpsc::Sender<HostCommand>, JoinHandle<()>);

#[derive(Default)]
struct Workers {
    owners: Vec<OwnerWorker>,
}
impl Workers {
    fn finish(self) {
        for (stopping, commands, _) in &self.owners {
            stopping.store(true, Ordering::SeqCst);
            let _ = commands.send(HostCommand::Stop);
        }
        for (_, _, worker) in self.owners {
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
        for (_, commands, _) in &workers.owners {
            let _ = commands.send(HostCommand::CloseReason(detail.to_owned()));
        }
    }
}
pub fn finish() {
    let pending = std::mem::take(&mut *workers().lock().unwrap());
    pending.finish();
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
                Duration::from_secs(5),
            );
        }
    }
}

/// What the local server's watch and renewal leave for the window.
#[derive(Debug, Default)]
pub(crate) struct ServerSignals {
    /// Another server runs, or the window's died.
    pub(crate) changed: AtomicBool,
    /// The renewed session is with another server process.
    pub(crate) replaced: AtomicBool,
}

pub struct LocalHost {
    stopping: Arc<AtomicBool>,
    commands: Option<mpsc::Sender<HostCommand>>,
    state_directory: Option<PathBuf>,
    signals: Arc<ServerSignals>,
    #[cfg(not(mobile))]
    reattach: Option<Arc<crate::host::reattach::Reattach>>,
}
impl std::fmt::Debug for LocalHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalHost").finish_non_exhaustive()
    }
}
impl LocalHost {
    pub fn state_directory(&self) -> Option<PathBuf> {
        self.state_directory.clone()
    }
    #[cfg(not(mobile))]
    pub(super) fn detached(
        state_directory: Option<PathBuf>,
        config: crate::host::LaunchConfig,
        data_dir: PathBuf,
        start_id: String,
        wake: rune::Waker,
    ) -> Self {
        let stopping = Arc::new(AtomicBool::new(false));
        let signals = Arc::new(ServerSignals::default());
        let reattach = Arc::new(crate::host::reattach::Reattach::new(
            config,
            data_dir,
            start_id,
            signals.clone(),
        ));
        reattach.watch(stopping.clone(), wake);
        Self {
            stopping,
            commands: None,
            state_directory,
            signals,
            reattach: Some(reattach),
        }
    }
    pub(crate) fn take_server_change(&self) -> bool {
        self.signals.changed.swap(false, Ordering::SeqCst)
    }
    pub(crate) fn take_server_replaced(&self) -> bool {
        self.signals.replaced.swap(false, Ordering::SeqCst)
    }
    pub(crate) fn forget_server_starts(&self) {
        #[cfg(not(mobile))]
        if let Some(reattach) = &self.reattach {
            reattach.forget_starts();
        }
    }
    #[cfg(test)]
    pub(crate) fn signals(&self) -> Arc<ServerSignals> {
        self.signals.clone()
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
        if let Some(reattach) = self.reattach.clone() {
            let (reply, receiver) = codenomad_client::bounded(1);
            let stopping = self.stopping.clone();
            let worker = std::thread::Builder::new()
                .name("codenomad-detached-renew".into())
                .spawn(move || {
                    let (outcome, session) = reattach.session(&stopping);
                    if let Some(session) = session {
                        update_detached_session(
                            reattach.data_dir(),
                            session.url,
                            &session.cookie_name,
                            &session.session_id,
                        );
                    }
                    let _ = reply.send_blocking(outcome);
                });
            if let Ok(worker) = worker
                && let Ok(mut pending) = renewals().lock()
            {
                pending.retain(|(_, worker)| !worker.is_finished());
                pending.push((self.stopping.clone(), worker));
            }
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
                    HostCommand::Stop => break,
                    HostCommand::Renew(reply) => {
                        let _ = reply.send_blocking(handler());
                    }
                }
            }
        });
        Self {
            stopping,
            commands: Some(commands),
            state_directory: None,
            signals: Arc::default(),
            #[cfg(not(mobile))]
            reattach: None,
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
