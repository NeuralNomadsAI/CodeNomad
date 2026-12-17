//! Explicit isolated local-server bootstrap; one worker owns process start through shutdown.
#[cfg(not(mobile))]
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
}
impl LocalHost {
    pub fn is_owned(&self) -> bool {
        self.owned
    }
    pub fn state_directory(&self) -> Option<PathBuf> {
        self.state_directory.clone()
    }
    #[cfg(all(test, not(mobile)))]
    pub(crate) fn attached(scope_id: Option<String>) -> Self {
        Self::attached_with_hold(scope_id, None)
    }
    #[cfg(not(mobile))]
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
