//! Owned desktop server lifetime. Call blocking methods from a worker thread.
mod config;
mod control;
#[cfg(not(mobile))]
pub(crate) mod detached;
mod dispatch;
mod lease;
mod lifecycle;
mod persistent;
mod protocol;
#[cfg(not(mobile))]
pub(crate) mod reattach;
#[cfg(not(mobile))]
pub(crate) mod runtime;
mod service_start;
use codenomad_client::backend::Backend;
use codenomad_host_process::OwnedProcess;
pub use config::LaunchConfig;
#[cfg(not(mobile))]
pub(crate) use config::profile_state_directory;
#[cfg(not(mobile))]
pub(crate) use config::standalone_state_directory;
#[cfg(all(not(test), not(mobile)))]
pub(crate) use config::tauri_client_state_sources;
pub(crate) use config::{discover_sibling_server, profile_name};
use control::{Control, PendingRenewal};
#[cfg(test)]
use control::{RenewalWait, request_managed_session, write_control_loop};
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(crate) use dispatch::register_browser_bridge;
#[cfg(test)]
use dispatch::{MAX_CONCURRENT_SERVICE_STARTS, dispatch_service_start};
#[cfg(not(mobile))]
#[allow(unused_imports)]
pub(crate) use lease::{AttachHold, desktop_scope_in_use, hold_attached, presence_in_use};
use std::{
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread::JoinHandle,
};
#[cfg(test)]
use std::{
    io::Write,
    sync::atomic::AtomicUsize,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Default)]
pub struct Controller {
    generation: Arc<AtomicU64>,
}
#[derive(Default)]
struct Output {
    token: Option<String>,
    url: Option<String>,
    cleanup: Option<bool>,
    failed: bool,
}
#[derive(Debug)]
pub enum ManagedRenewal {
    Renewed(Backend),
    Denied,
    Transient,
    /// No local server answers and none was started.
    Unavailable,
}
pub struct ChildHost {
    process: OwnedProcess,
    authority: Arc<AtomicU64>,
    generation: u64,
    cookie: String,
    output: Arc<Mutex<Output>>,
    writer: mpsc::SyncSender<Control>,
    pending_renewal: Arc<Mutex<Option<PendingRenewal>>>,
    pending_close_reason: Arc<Mutex<Option<String>>>,
    stdout_closed: Arc<AtomicBool>,
    shutdown: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    url: String,
    stopped: bool,
    lease: Option<HostLease>,
}
#[allow(dead_code)] // Held strictly for Drop-based OS lock lifetime.
enum HostLease {
    Persistent(persistent::Lease),
    Desktop(lease::DesktopLease),
}
#[derive(Debug)]
pub struct StopReport {
    #[cfg(test)]
    pub forced: bool,
    #[cfg(test)]
    pub native_cleanup_confirmed: bool,
    #[cfg(test)]
    pub exit_code: Option<i32>,
}
impl Controller {
    #[cfg(test)]
    pub fn launch(&self, config: LaunchConfig) -> io::Result<ChildHost> {
        self.launch_with_lease_hook(config, || {})
    }

    #[cfg(test)]
    pub(crate) fn launch_with_lease_hook(
        &self,
        config: LaunchConfig,
        on_lease: impl FnOnce(),
    ) -> io::Result<ChildHost> {
        let never = AtomicBool::new(false);
        self.launch_cancellable(config, &never, on_lease)
    }

    pub(crate) fn launch_cancellable(
        &self,
        config: LaunchConfig,
        cancel: &AtomicBool,
        on_lease: impl FnOnce(),
    ) -> io::Result<ChildHost> {
        if cancel.load(Ordering::SeqCst) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Backend startup cancelled",
            ));
        }
        let lease = match persistent::acquire(&config)? {
            Some(lease) => Some(HostLease::Persistent(lease)),
            None => lease::acquire(&config)?.map(HostLease::Desktop),
        };
        if cancel.load(Ordering::SeqCst) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Backend startup cancelled",
            ));
        }
        on_lease();
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        ChildHost::start(config, self.generation.clone(), generation, lease, cancel)
    }
}

#[cfg(test)]
mod tests;
