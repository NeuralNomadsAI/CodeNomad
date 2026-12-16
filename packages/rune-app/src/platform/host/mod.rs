//! Owned desktop server lifetime. Call blocking methods from a worker thread.
mod config;
mod lease;
mod persistent;
mod protocol;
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
#[cfg(not(mobile))]
pub(crate) use lease::{
    AttachHold, desktop_scope_in_use, has_attached_windows, hold_attached, presence_in_use,
};
#[cfg(not(mobile))]
pub(crate) use protocol::loopback_url;
use std::{
    io::{self, BufReader, Write},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc::{self},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const MAX_CONCURRENT_SERVICE_STARTS: usize = 4;
const MAX_CONCURRENT_DEVELOPER_REQUESTS: usize = 8;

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
struct PendingRenewal {
    id: String,
    reply: mpsc::SyncSender<Option<String>>,
}
#[derive(Debug)]
pub enum ManagedRenewal {
    Renewed(Backend),
    Denied,
    Transient,
}

enum Control {
    Native {
        response: String,
        expires: Instant,
        deadline: u64,
    },
    RenewSession {
        id: String,
        command: String,
        deadline: Instant,
    },
    Wake,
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
impl ChildHost {
    fn start(
        config: LaunchConfig,
        authority: Arc<AtomicU64>,
        generation: u64,
        lease: Option<HostLease>,
        cancel: &AtomicBool,
    ) -> io::Result<Self> {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        let cookie = format!("codenomad_session_{}_{nonce}", std::process::id());
        let mut process = OwnedProcess::spawn(&mut config.command(&cookie)?)?;
        let stdin = process
            .take_stdin()
            .ok_or_else(|| io::Error::other("Backend stdin unavailable"))?;
        let stdout = process
            .take_stdout()
            .ok_or_else(|| io::Error::other("Backend stdout unavailable"))?;
        let stderr = process
            .take_stderr()
            .ok_or_else(|| io::Error::other("Backend stderr unavailable"))?;
        let output = Arc::new(Mutex::new(Output::default()));
        let pending_renewal = Arc::new(Mutex::new(None::<PendingRenewal>));
        let pending_close_reason = Arc::new(Mutex::new(None::<String>));
        let stdout_closed = Arc::new(AtomicBool::new(false));
        let (writer, receiver) = mpsc::sync_channel::<Control>(32);
        let shutdown = Arc::new(AtomicBool::new(false));
        let writer_shutdown = shutdown.clone();
        let writer_authority = authority.clone();
        let writer_pending = pending_renewal.clone();
        let writer_close_reason = pending_close_reason.clone();
        let writer_thread = thread::spawn(move || {
            write_control_loop(
                stdin,
                receiver,
                writer_shutdown,
                writer_authority,
                generation,
                writer_pending,
                writer_close_reason,
            );
        });
        let native_identity = format!(
            "rune:{}",
            config::scope_suffix(&config.profile, &config.config_identity)
        );
        let run_id = codenomad_client::http::random_uuid_v4()
            .unwrap_or_else(|_| format!("run-{}-{nonce}", std::process::id()));
        let host_identity = Arc::new(crate::platform::automation::HostIdentity {
            native_identity,
            run_id,
        });
        let reader_output = output.clone();
        let reader_authority = authority.clone();
        let reader_renewal = pending_renewal.clone();
        let reader_closed = stdout_closed.clone();
        let reader_shutdown = shutdown.clone();
        let active_service_starts = Arc::new(AtomicUsize::new(0));
        let active_developer_requests = Arc::new(AtomicUsize::new(0));
        let replies = writer.clone();
        let stdout_thread = thread::spawn(move || {
            let result = protocol::pump(BufReader::new(stdout), |line| {
                if reader_authority.load(Ordering::SeqCst) != generation {
                    return;
                }
                let Some(line) = line else {
                    return;
                };
                match protocol::classify(line) {
                    protocol::Line::Token(token) => {
                        if !token.is_empty() {
                            reader_output.lock().unwrap().token = Some(token);
                        }
                    }
                    protocol::Line::Ready(url) => reader_output.lock().unwrap().url = Some(url),
                    protocol::Line::ManagedSession { id, session } => {
                        let mut pending = reader_renewal.lock().unwrap();
                        if pending.as_ref().is_some_and(|request| request.id == id)
                            && let Some(request) = pending.take()
                        {
                            let _ = request.reply.try_send(session);
                        }
                    }
                    protocol::Line::Shutdown(complete) => {
                        reader_output.lock().unwrap().cleanup = Some(complete)
                    }
                    protocol::Line::Native {
                        response,
                        expires,
                        deadline,
                    } => {
                        let _ = replies.try_send(Control::Native {
                            response,
                            expires,
                            deadline,
                        });
                    }
                    protocol::Line::NativeServiceStart {
                        id,
                        params,
                        expires,
                        deadline,
                    } => {
                        dispatch_service_start(
                            id,
                            params,
                            expires,
                            deadline,
                            &active_service_starts,
                            &reader_shutdown,
                            &reader_authority,
                            generation,
                            &replies,
                        );
                    }
                    protocol::Line::NativeDeveloper {
                        id,
                        method,
                        params,
                        expires,
                        deadline,
                    } => {
                        dispatch_developer(
                            id,
                            method,
                            params,
                            expires,
                            deadline,
                            &host_identity,
                            &active_developer_requests,
                            &reader_shutdown,
                            &reader_authority,
                            generation,
                            &replies,
                        );
                    }
                    protocol::Line::Diagnostic => {}
                }
            });
            reader_closed.store(true, Ordering::SeqCst);
            reader_renewal.lock().unwrap().take();
            if result.is_err() {
                reader_output.lock().unwrap().failed = true;
            }
        });
        // Drain diagnostics without retaining secrets or unbounded output.
        let stderr_output = output.clone();
        let stderr_thread = thread::spawn(move || {
            if protocol::pump(BufReader::new(stderr), |_| {}).is_err() {
                stderr_output.lock().unwrap().failed = true;
            }
        });
        let mut host = Self {
            process,
            authority,
            generation,
            cookie,
            output,
            writer,
            pending_renewal,
            pending_close_reason,
            stdout_closed,
            shutdown,
            threads: vec![writer_thread, stdout_thread, stderr_thread],
            url: String::new(),
            stopped: false,
            lease,
        };
        const STARTUP_ABORT_GRACE: Duration = Duration::from_millis(250);
        let deadline = Instant::now() + config.startup_timeout;
        loop {
            if cancel.load(Ordering::SeqCst) {
                let _ = host.stop_with_grace(STARTUP_ABORT_GRACE);
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Backend startup cancelled",
                ));
            }
            if !host.current() {
                let _ = host.stop_with_grace(STARTUP_ABORT_GRACE);
                return Err(io::Error::other("Backend launch superseded"));
            }
            {
                let output = host.output.lock().unwrap();
                if let (Some(url), Some(_)) = (&output.url, &output.token) {
                    host.url = url.clone();
                    break;
                }
                if output.failed {
                    drop(output);
                    let _ = host.stop_with_grace(STARTUP_ABORT_GRACE);
                    return Err(io::Error::other("Backend output failed"));
                }
            }
            if host.process.try_wait()?.is_some() {
                let _ = host.stop_with_grace(STARTUP_ABORT_GRACE);
                return Err(io::Error::other("Backend exited before readiness"));
            }
            if Instant::now() >= deadline {
                let _ = host.stop_with_grace(STARTUP_ABORT_GRACE);
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Backend startup timed out",
                ));
            }
            thread::sleep(Duration::from_millis(10));
        }
        Ok(host)
    }
    fn current(&self) -> bool {
        self.authority.load(Ordering::SeqCst) == self.generation
    }
    pub fn has_exited(&mut self) -> bool {
        self.stopped || self.process.try_wait().ok().flatten().is_some()
    }
    #[cfg(test)]
    pub fn generation(&self) -> u64 {
        self.generation
    }
    #[cfg(not(mobile))]
    pub fn cookie_name(&self) -> &str {
        &self.cookie
    }
    pub fn connect(&mut self) -> io::Result<Backend> {
        if !self.current() || self.process.try_wait()?.is_some() {
            return Err(io::Error::other("Backend generation unavailable"));
        }
        let token = self
            .output
            .lock()
            .unwrap()
            .token
            .take()
            .ok_or_else(|| io::Error::other("Bootstrap token already consumed"))?;
        // Errors deliberately exclude the authentication request or token.
        let backend =
            crate::platform::block_on(Backend::connect_with_bootstrap(&self.url, "", Some(&token)))
                .map_err(|_| io::Error::other("Backend bootstrap authentication failed"))?;
        if !self.current() || self.process.try_wait()?.is_some() {
            return Err(io::Error::other(
                "Backend generation changed during authentication",
            ));
        }
        Ok(backend)
    }
    /// Ask the owned child process over stdin to renew an expired bootstrap-only session.
    pub fn renew_managed_session(&mut self, cancel: &AtomicBool) -> io::Result<ManagedRenewal> {
        if self.stopped
            || self.url.is_empty()
            || cancel.load(Ordering::SeqCst)
            || !self.current()
            || self.stdout_closed.load(Ordering::SeqCst)
            || self.process.try_wait()?.is_some()
        {
            return Ok(ManagedRenewal::Denied);
        }
        let id = codenomad_client::http::random_uuid_v4()
            .map_err(|_| io::Error::other("Backend renewal request id unavailable"))?;
        let deadline = Instant::now() + Duration::from_secs(3);
        let outcome = request_managed_session(
            &self.pending_renewal,
            &self.writer,
            &self.stdout_closed,
            cancel,
            || self.current(),
            id,
            deadline,
        );
        if self.stopped
            || cancel.load(Ordering::SeqCst)
            || !self.current()
            || self.process.try_wait()?.is_some()
        {
            return Ok(ManagedRenewal::Denied);
        }
        match outcome {
            RenewalWait::Token(session) => {
                let backend =
                    Backend::connect_with_session_cookie(&self.url, &self.cookie, &session)
                        .map_err(|_| io::Error::other("Backend session renewal failed"))?;
                Ok(ManagedRenewal::Renewed(backend))
            }
            RenewalWait::Denied => Ok(ManagedRenewal::Denied),
            RenewalWait::Transient => Ok(ManagedRenewal::Transient),
        }
    }
    pub(crate) fn log_close_reason(&self, detail: &str) {
        if let Ok(mut slot) = self.pending_close_reason.lock() {
            *slot = Some(protocol::close_reason_command(detail));
        }
        let _ = self.writer.try_send(Control::Wake);
    }
    pub fn stop(&mut self) -> io::Result<StopReport> {
        let grace = if cfg!(windows) {
            Duration::from_secs(2)
        } else {
            Duration::from_secs(30)
        };
        self.stop_with_grace(grace)
    }
    fn stop_with_grace(&mut self, grace: Duration) -> io::Result<StopReport> {
        self.pending_renewal.lock().unwrap().take();
        if self.stopped {
            let status = self.process.try_wait()?;
            #[cfg(not(test))]
            let _ = status;
            return Ok(StopReport {
                #[cfg(test)]
                forced: false,
                #[cfg(test)]
                native_cleanup_confirmed: self.output.lock().unwrap().cleanup == Some(true),
                #[cfg(test)]
                exit_code: status.and_then(|s| s.code()),
            });
        }
        // Keep this generation active during graceful drain so its final cleanup
        // receipt is consumed; an already replaced generation remains fenced.
        self.shutdown.store(true, Ordering::SeqCst);
        let mut deadline = Instant::now() + grace;
        let mut forced = false;
        let status = loop {
            let status = self.process.try_wait()?;
            if status.is_some() && self.process.family_is_empty()? {
                break status;
            }
            if Instant::now() >= deadline {
                if forced {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "Owned backend containment did not empty",
                    ));
                }
                self.process.terminate()?;
                forced = true;
                deadline = Instant::now() + Duration::from_secs(2);
            }
            thread::sleep(Duration::from_millis(10));
        };
        let drain_deadline = Instant::now() + Duration::from_secs(2);
        while self.threads.iter().any(|thread| !thread.is_finished()) {
            if Instant::now() >= drain_deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Owned backend readers did not drain",
                ));
            }
            thread::sleep(Duration::from_millis(10));
        }
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
        let _ = self.authority.compare_exchange(
            self.generation,
            self.generation + 1,
            Ordering::SeqCst,
            Ordering::SeqCst,
        );
        self.stopped = true;
        self.lease.take();
        #[cfg(not(test))]
        let _ = status;
        Ok(StopReport {
            #[cfg(test)]
            forced,
            #[cfg(test)]
            native_cleanup_confirmed: self.output.lock().unwrap().cleanup == Some(true),
            #[cfg(test)]
            exit_code: status.and_then(|s| s.code()),
        })
    }
}
impl Drop for ChildHost {
    fn drop(&mut self) {
        if !self.stopped {
            let _ = self.stop();
        }
    }
}
#[derive(Debug, PartialEq, Eq)]
enum RenewalWait {
    Token(String),
    Denied,
    Transient,
}

fn flush_close_reason<W: Write>(
    stdin: &mut W,
    pending_close_reason: &Mutex<Option<String>>,
) -> bool {
    let Some(command) = pending_close_reason
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
    else {
        return true;
    };
    stdin
        .write_all(command.as_bytes())
        .and_then(|_| stdin.flush())
        .is_ok()
}

fn write_control_loop<W: Write>(
    mut stdin: W,
    receiver: mpsc::Receiver<Control>,
    shutdown: Arc<AtomicBool>,
    authority: Arc<AtomicU64>,
    generation: u64,
    pending_renewal: Arc<Mutex<Option<PendingRenewal>>>,
    pending_close_reason: Arc<Mutex<Option<String>>>,
) {
    loop {
        if !flush_close_reason(&mut stdin, &pending_close_reason) {
            break;
        }
        if shutdown.load(Ordering::SeqCst) {
            if flush_close_reason(&mut stdin, &pending_close_reason) {
                let _ = stdin
                    .write_all(protocol::SHUTDOWN)
                    .and_then(|_| stdin.flush());
            }
            break;
        }
        let control = match receiver.recv_timeout(Duration::from_millis(20)) {
            Ok(control) => control,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) => break,
        };
        match control {
            Control::Wake => {}
            Control::Native {
                response,
                expires,
                deadline,
            } => {
                if authority.load(Ordering::SeqCst) == generation {
                    let response = protocol::fenced_response(response, expires, deadline);
                    if stdin
                        .write_all(response.as_bytes())
                        .and_then(|_| stdin.flush())
                        .is_err()
                    {
                        break;
                    }
                }
            }
            Control::RenewSession {
                id,
                command,
                deadline,
            } => {
                let still_pending = authority.load(Ordering::SeqCst) == generation
                    && !shutdown.load(Ordering::SeqCst)
                    && Instant::now() < deadline
                    && pending_renewal
                        .lock()
                        .unwrap()
                        .as_ref()
                        .is_some_and(|pending| pending.id == id);
                if still_pending
                    && stdin
                        .write_all(command.as_bytes())
                        .and_then(|_| stdin.flush())
                        .is_err()
                {
                    break;
                }
            }
        }
    }
}

fn request_managed_session(
    pending_renewal: &Arc<Mutex<Option<PendingRenewal>>>,
    writer: &mpsc::SyncSender<Control>,
    stdout_closed: &AtomicBool,
    cancel: &AtomicBool,
    current: impl Fn() -> bool,
    id: String,
    deadline: Instant,
) -> RenewalWait {
    let (reply, receiver) = mpsc::sync_channel(1);
    {
        let mut pending = pending_renewal.lock().unwrap();
        if pending.is_some()
            || stdout_closed.load(Ordering::SeqCst)
            || cancel.load(Ordering::SeqCst)
            || !current()
        {
            return RenewalWait::Denied;
        }
        *pending = Some(PendingRenewal {
            id: id.clone(),
            reply,
        });
    }
    let command = protocol::renew_command(&id);
    if writer
        .try_send(Control::RenewSession {
            id,
            command,
            deadline,
        })
        .is_err()
    {
        pending_renewal.lock().unwrap().take();
        return RenewalWait::Transient;
    }
    let outcome = loop {
        if cancel.load(Ordering::SeqCst) || !current() {
            break RenewalWait::Denied;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break if stdout_closed.load(Ordering::SeqCst) {
                RenewalWait::Denied
            } else {
                RenewalWait::Transient
            };
        }
        match receiver.recv_timeout(remaining.min(Duration::from_millis(25))) {
            Ok(Some(token)) => break RenewalWait::Token(token),
            Ok(None) => break RenewalWait::Denied,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if stdout_closed.load(Ordering::SeqCst) {
                    break RenewalWait::Denied;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break RenewalWait::Denied,
        }
    };
    pending_renewal.lock().unwrap().take();
    outcome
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
fn dispatch_service_start(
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
            let _permit = permit;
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
fn dispatch_developer(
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
                    return crate::preview::native_browser_bridge::accept(
                        &method,
                        params,
                        expires,
                        is_cancelled.clone(),
                    );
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

#[cfg(test)]
mod tests;
