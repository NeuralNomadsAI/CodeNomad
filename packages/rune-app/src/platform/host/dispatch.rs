//! Bounded asynchronous dispatchers for backend-to-host native requests.
use super::{control::Control, protocol, service_start};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::Instant,
};

pub(super) const MAX_CONCURRENT_SERVICE_STARTS: usize = 4;
const MAX_CONCURRENT_DEVELOPER_REQUESTS: usize = 8;

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(crate) type BrowserBridgeHandler = fn(
    &str,
    serde_json::Value,
    Instant,
    Arc<dyn Fn() -> bool + Send + Sync>,
) -> Result<serde_json::Value, String>;

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
static BROWSER_BRIDGE: std::sync::OnceLock<BrowserBridgeHandler> = std::sync::OnceLock::new();

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(crate) fn register_browser_bridge(handler: BrowserBridgeHandler) {
    let _ = BROWSER_BRIDGE.set(handler);
}

struct ConcurrencyPermit(Arc<AtomicUsize>);

impl ConcurrencyPermit {
    fn try_acquire(active: &Arc<AtomicUsize>, limit: usize) -> Option<Self> {
        let mut current = active.load(Ordering::SeqCst);
        loop {
            if current >= limit {
                return None;
            }
            match active.compare_exchange(current, current + 1, Ordering::SeqCst, Ordering::SeqCst)
            {
                Ok(_) => return Some(Self(active.clone())),
                Err(next) => current = next,
            }
        }
    }
}

impl Drop for ConcurrencyPermit {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn dispatch_service_start(
    id: String,
    params: serde_json::Value,
    expires: Instant,
    deadline: u64,
    active: &Arc<AtomicUsize>,
    shutdown: &Arc<AtomicBool>,
    authority: &Arc<AtomicU64>,
    generation: u64,
    replies: &mpsc::SyncSender<Control>,
) {
    let Some(permit) = ConcurrencyPermit::try_acquire(active, MAX_CONCURRENT_SERVICE_STARTS) else {
        let _ = replies.try_send(Control::Native {
            response: protocol::native_error(&id, "OpenCode service start failed"),
            expires,
            deadline,
        });
        return;
    };
    let shutdown = shutdown.clone();
    let authority = authority.clone();
    let worker_replies = replies.clone();
    let worker_id = id.clone();
    let spawn = thread::Builder::new()
        .name("codenomad-service-start".into())
        .spawn(move || {
            let permit = permit;
            let response = match service_start::run(params, deadline, || {
                shutdown.load(Ordering::SeqCst) || authority.load(Ordering::SeqCst) != generation
            }) {
                Ok(result) => protocol::native_ok(&worker_id, result),
                Err(service_start::Error::Expired) => {
                    protocol::native_error(&worker_id, "Native request expired before execution")
                }
                Err(service_start::Error::Failed) => {
                    protocol::native_error(&worker_id, "OpenCode service start failed")
                }
                Err(service_start::Error::Cancelled) => return,
            };
            drop(permit);
            if !shutdown.load(Ordering::SeqCst) && authority.load(Ordering::SeqCst) == generation {
                let _ = worker_replies.try_send(Control::Native {
                    response,
                    expires,
                    deadline,
                });
            }
        });
    if spawn.is_err() {
        let _ = replies.try_send(Control::Native {
            response: protocol::native_error(&id, "OpenCode service start failed"),
            expires,
            deadline,
        });
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn dispatch_developer(
    id: String,
    method: String,
    params: serde_json::Value,
    expires: Instant,
    deadline: u64,
    identity: &Arc<crate::platform::automation::HostIdentity>,
    active: &Arc<AtomicUsize>,
    shutdown: &Arc<AtomicBool>,
    authority: &Arc<AtomicU64>,
    generation: u64,
    replies: &mpsc::SyncSender<Control>,
) {
    let Some(permit) = ConcurrencyPermit::try_acquire(active, MAX_CONCURRENT_DEVELOPER_REQUESTS)
    else {
        let _ = replies.try_send(Control::Native {
            response: protocol::native_error(&id, "Too many concurrent native automation requests"),
            expires,
            deadline,
        });
        return;
    };
    let identity = identity.clone();
    let shutdown = shutdown.clone();
    let authority = authority.clone();
    let worker_replies = replies.clone();
    let worker_id = id.clone();
    let spawn = thread::Builder::new()
        .name("codenomad-developer-automation".into())
        .spawn(move || {
            let _permit = permit;
            let is_cancelled = Arc::new(move || {
                shutdown.load(Ordering::SeqCst) || authority.load(Ordering::SeqCst) != generation
            });
            let run = || {
                #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
                if matches!(method.as_str(), "browser.probe" | "browser.execute") {
                    let Some(accept) = BROWSER_BRIDGE.get() else {
                        return Err("Browser preview window is unavailable".into());
                    };
                    return accept(&method, params, expires, is_cancelled.clone());
                }
                crate::platform::automation::handle_native_request(
                    &method,
                    &params,
                    &identity,
                    expires,
                    &*is_cancelled,
                )
            };
            let response = match run() {
                Ok(result) => protocol::native_ok(&worker_id, result),
                Err(message) => protocol::native_error(&worker_id, &message),
            };
            if !is_cancelled() {
                let _ = worker_replies.try_send(Control::Native {
                    response,
                    expires,
                    deadline,
                });
            }
        });
    if spawn.is_err() {
        let _ = replies.try_send(Control::Native {
            response: protocol::native_error(&id, "Native automation worker unavailable"),
            expires,
            deadline,
        });
    }
}
