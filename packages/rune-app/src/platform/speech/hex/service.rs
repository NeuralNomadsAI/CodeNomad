//! Embedded Hex process lifecycle manager (spawn, health check, prewarm, file snapshot guard,
//! 180 s idle retirement).
use std::{
    fs,
    io::{self, BufRead, BufReader, Read},
    path::PathBuf,
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use codenomad_host_process::{
    OwnedProcess,
    file_stamp::{FileStamp, check_plain_directory, file_stamp},
};

use super::{
    http::{Endpoint, HexError, RejectProxy},
    manifest::HexInstallation,
};

const IDLE_TIMEOUT: Duration = Duration::from_secs(180);
const STARTUP_TIMEOUT: Duration = Duration::from_secs(10);
const TRANSCRIBE_TIMEOUT: Duration = Duration::from_secs(120);

pub(super) struct Snapshot {
    directories: Vec<PathBuf>,
    files: Vec<(PathBuf, FileStamp)>,
}

impl Snapshot {
    pub(super) fn read(directories: &[PathBuf], files: &[PathBuf]) -> io::Result<Self> {
        for dir in directories {
            check_plain_directory(dir)?;
        }
        let stamped = files
            .iter()
            .map(|path| Ok((path.clone(), file_stamp(path)?)))
            .collect::<io::Result<Vec<_>>>()?;
        Ok(Self {
            directories: directories.to_vec(),
            files: stamped,
        })
    }

    pub(super) fn unchanged(&self) -> bool {
        self.directories
            .iter()
            .all(|dir| check_plain_directory(dir).is_ok())
            && self
                .files
                .iter()
                .all(|(path, prev)| file_stamp(path).is_ok_and(|now| now == *prev))
    }
}

struct RunningInstance {
    generation: u64,
    key: String,
    process: Option<OwnedProcess>,
    log: PathBuf,
    _proxy: RejectProxy,
    endpoint: Endpoint,
    idle_until: Instant,
}

impl RunningInstance {
    fn expired(&mut self) -> bool {
        Instant::now() >= self.idle_until
            || self
                .process
                .as_mut()
                .is_some_and(|p| !matches!(p.try_wait(), Ok(None)))
    }
}

impl Drop for RunningInstance {
    fn drop(&mut self) {
        if let Some(mut process) = self.process.take() {
            let _ = process.terminate();
        }
        if self
            .log
            .parent()
            .and_then(|p| p.symlink_metadata().ok())
            .is_some_and(|m| m.file_type().is_dir())
        {
            let _ = fs::remove_file(&self.log);
        }
    }
}

/// Returns a one-token channel's token.
struct TokenGuard {
    tx: codenomad_client::Sender<()>,
}

impl Drop for TokenGuard {
    fn drop(&mut self) {
        let _ = self.tx.try_send(());
    }
}

#[derive(Default)]
struct ServiceState {
    instance: Option<RunningInstance>,
    active_requests: usize,
    retire_when_idle: bool,
}

struct ActiveRequestGuard {
    state: Arc<Mutex<ServiceState>>,
    generation: Arc<AtomicU64>,
}

impl Drop for ActiveRequestGuard {
    fn drop(&mut self) {
        let dropped = {
            let mut guard = self.state.lock().unwrap();
            guard.active_requests = guard.active_requests.saturating_sub(1);
            if guard.active_requests == 0 && guard.retire_when_idle {
                guard.retire_when_idle = false;
                let taken = guard.instance.take();
                if taken.is_some() {
                    self.generation.fetch_add(1, Ordering::AcqRel);
                }
                taken
            } else {
                None
            }
        };
        HexService::retire_async(dropped);
    }
}

pub(super) struct HexService {
    state: Arc<Mutex<ServiceState>>,
    generation: Arc<AtomicU64>,
    start_tx: codenomad_client::Sender<()>,
    start_rx: codenomad_client::Receiver<()>,
    turn_tx: codenomad_client::Sender<()>,
    turn_rx: codenomad_client::Receiver<()>,
}

impl Default for HexService {
    fn default() -> Self {
        let (start_tx, start_rx) = codenomad_client::bounded(1);
        let _ = start_tx.try_send(());
        let (turn_tx, turn_rx) = codenomad_client::bounded(1);
        let _ = turn_tx.try_send(());
        Self {
            state: Arc::new(Mutex::new(ServiceState::default())),
            generation: Arc::new(AtomicU64::new(0)),
            start_tx,
            start_rx,
            turn_tx,
            turn_rx,
        }
    }
}

impl HexService {
    fn enter_request(&self) -> ActiveRequestGuard {
        self.state.lock().unwrap().active_requests += 1;
        ActiveRequestGuard {
            state: self.state.clone(),
            generation: self.generation.clone(),
        }
    }

    pub(super) fn stop(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        let dropped = {
            let mut guard = self.state.lock().unwrap();
            guard.retire_when_idle = false;
            guard.instance.take()
        };
        drop(dropped);
    }

    /// Retires the running Hex instance immediately when idle, or defers retirement until the
    /// last in-flight transcription or prewarm completes so active requests are never aborted.
    pub(super) fn retire_if_idle(&self) {
        let dropped = {
            let mut guard = self.state.lock().unwrap();
            if guard.active_requests > 0 {
                guard.retire_when_idle = true;
                None
            } else {
                guard.retire_when_idle = false;
                let taken = guard.instance.take();
                if taken.is_some() {
                    self.generation.fetch_add(1, Ordering::AcqRel);
                }
                taken
            }
        };
        Self::retire_async(dropped);
    }

    pub(super) fn cancel_retire(&self) {
        self.state.lock().unwrap().retire_when_idle = false;
    }

    fn retire_async(stale: Option<RunningInstance>) {
        if let Some(inst) = stale {
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                drop(handle.spawn_blocking(move || drop(inst)));
            } else {
                drop(inst);
            }
        }
    }

    fn retire_process_async(process: OwnedProcess) {
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            drop(handle.spawn_blocking(move || drop(process)));
        } else {
            drop(process);
        }
    }

    fn stop_if_generation(&self, expected: u64) {
        if self.generation.load(Ordering::Acquire) != expected {
            return;
        }
        let dropped = {
            let mut guard = self.state.lock().unwrap();
            if guard
                .instance
                .as_ref()
                .is_some_and(|inst| inst.generation == expected)
            {
                self.generation.fetch_add(1, Ordering::AcqRel);
                guard.instance.take()
            } else {
                None
            }
        };
        Self::retire_async(dropped);
    }

    fn lookup_cached(&self, key: &str) -> Option<(u64, Endpoint)> {
        let (cached, stale) = {
            let mut guard = self.state.lock().unwrap();
            if guard
                .instance
                .as_mut()
                .is_some_and(|inst| inst.key == key && !inst.expired())
            {
                let inst = guard.instance.as_mut().unwrap();
                inst.idle_until = Instant::now() + IDLE_TIMEOUT;
                (Some((inst.generation, inst.endpoint.clone())), None)
            } else {
                let stale = guard.instance.take();
                if stale.is_some() {
                    // Advance generation on retirement so the next spawn never reuses an old ID.
                    self.generation.fetch_add(1, Ordering::AcqRel);
                }
                (None, stale)
            }
        };
        // Always drop `OwnedProcess` off the mutex and off async worker threads.
        Self::retire_async(stale);
        cached
    }

    pub(super) async fn transcribe(
        &self,
        installation: HexInstallation,
        wav: Vec<u8>,
        cancelled: &codenomad_client::Receiver<()>,
    ) -> Result<String, HexError> {
        if !super::super::wav::is_canonical_mono_s16le_wav(&wav) {
            return Err(HexError::Failed);
        }
        let _active = self.enter_request();
        let (generation, endpoint) = self.endpoint(installation, cancelled).await?;
        let result = self.ask(endpoint, wav, cancelled, || true).await;
        match result {
            Ok(transcript) => {
                if let Some(inst) = self.state.lock().unwrap().instance.as_mut()
                    && inst.generation == generation
                {
                    inst.idle_until = Instant::now() + IDLE_TIMEOUT;
                }
                Ok(transcript)
            }
            Err(HexError::Cancelled) => Err(HexError::Cancelled),
            Err(err) => {
                self.stop_if_generation(generation);
                Err(err)
            }
        }
    }

    /// The words of a recording still being made, and how long Hex took for them, startup aside.
    /// It starts Hex as the final transcription would, its failure leaves the process running,
    /// and it gives up a turn that comes once `wanted` is false.
    pub(super) async fn preview(
        &self,
        installation: HexInstallation,
        wav: Vec<u8>,
        wanted: impl Fn() -> bool,
    ) -> Result<(String, Duration), HexError> {
        let _active = self.enter_request();
        // The startup outlives the recording: the final transcription needs the same process.
        let (_keep, never) = codenomad_client::bounded(1);
        let (_, endpoint) = self.endpoint(installation, &never).await?;
        // Timed from its turn: waiting for another recording says nothing of Hex's speed.
        let started = std::sync::OnceLock::new();
        let turn = &started;
        let wanted = move || {
            let _ = turn.set(Instant::now());
            wanted()
        };
        let words = self.ask(endpoint, wav, &never, wanted).await?;
        Ok((
            words,
            started.get().map_or(Duration::ZERO, Instant::elapsed),
        ))
    }

    /// Hex takes one recording at a time and finishes it even when its caller hangs up: the
    /// request runs on its own task and keeps the turn until Hex answers. `cancelled` ends only
    /// the wait.
    async fn ask(
        &self,
        endpoint: Endpoint,
        wav: Vec<u8>,
        cancelled: &codenomad_client::Receiver<()>,
        wanted: impl Fn() -> bool,
    ) -> Result<String, HexError> {
        let Some(Ok(())) =
            super::super::cancellable_or_shutdown(cancelled, self.turn_rx.recv()).await
        else {
            return Err(HexError::Cancelled);
        };
        let turn = TokenGuard {
            tx: self.turn_tx.clone(),
        };
        if !wanted() {
            return Err(HexError::Cancelled);
        }
        let active = self.enter_request();
        let request = tokio::spawn(async move {
            let _held = (turn, active);
            let (_keep, never) = codenomad_client::bounded(1);
            endpoint.transcribe(wav, TRANSCRIBE_TIMEOUT, &never).await
        });
        match super::super::cancellable_or_shutdown(cancelled, request).await {
            None => Err(HexError::Cancelled),
            Some(answer) => answer.unwrap_or(Err(HexError::Failed)),
        }
    }

    /// The running Hex for `installation`, started if needed.
    async fn endpoint(
        &self,
        installation: HexInstallation,
        cancelled: &codenomad_client::Receiver<()>,
    ) -> Result<(u64, Endpoint), HexError> {
        let snapshot =
            Snapshot::read(&installation.directories, &installation.files).map_err(|_| {
                self.generation.fetch_add(1, Ordering::AcqRel);
                let stale = self.state.lock().unwrap().instance.take();
                Self::retire_async(stale);
                HexError::Unavailable
            })?;

        let (generation, endpoint) = if let Some(hit) = self.lookup_cached(&installation.key) {
            hit
        } else {
            // Serialize startup so concurrent dictations never spawn duplicate Hex processes.
            let Some(Ok(())) =
                super::super::cancellable_or_shutdown(cancelled, self.start_rx.recv()).await
            else {
                return Err(HexError::Cancelled);
            };
            let _start_guard = TokenGuard {
                tx: self.start_tx.clone(),
            };
            if let Some(hit) = self.lookup_cached(&installation.key) {
                hit
            } else {
                let generation = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
                let install_for_verify = installation.clone();
                let verified = super::super::cancellable_or_shutdown(
                    cancelled,
                    tokio::task::spawn_blocking(move || {
                        super::manifest::verify_installation_integrity(&install_for_verify)
                    }),
                )
                .await;
                match verified {
                    None => return Err(HexError::Cancelled),
                    Some(Ok(Ok(()))) => {}
                    Some(_) => {
                        self.stop_if_generation(generation);
                        return Err(HexError::Unavailable);
                    }
                }
                let ep = self
                    .start_and_warm(&installation, generation, &snapshot, cancelled)
                    .await?;
                (generation, ep)
            }
        };

        if !snapshot.unchanged() || self.generation.load(Ordering::Acquire) != generation {
            self.stop_if_generation(generation);
            return Err(HexError::Unavailable);
        }
        Ok((generation, endpoint))
    }

    async fn start_and_warm(
        &self,
        install: &HexInstallation,
        generation: u64,
        snapshot: &Snapshot,
        cancelled: &codenomad_client::Receiver<()>,
    ) -> Result<Endpoint, HexError> {
        let proxy = RejectProxy::start()?;
        let address = format!("http://{}", proxy.addr);
        let mut command = Command::new(&install.executable);
        #[cfg(test)]
        if let Some(args) = &install.args_override {
            command.args(args);
        } else {
            command.args(["service", "--embedded"]);
        }
        #[cfg(not(test))]
        command.args(["service", "--embedded"]);

        command
            .current_dir(install.executable.parent().ok_or(HexError::Failed)?)
            .env_clear()
            .envs(
                [
                    "HOME",
                    "USERPROFILE",
                    "SYSTEMROOT",
                    "WINDIR",
                    "SystemDrive",
                    "TEMP",
                    "TMP",
                    "TMPDIR",
                ]
                .into_iter()
                .filter_map(|name| std::env::var_os(name).map(|value| (name, value))),
            )
            .env("HEX_APPLICATION_SUPPORT_DIR", &install.support)
            .env("HTTPS_PROXY", &address)
            .env("HTTP_PROXY", &address)
            .env("ALL_PROXY", &address)
            .env("RUST_LOG", "error");

        /// Retires a spawned child off the Tokio worker thread on any early return before handoff.
        struct ProcessGuard(Option<OwnedProcess>);
        impl Drop for ProcessGuard {
            fn drop(&mut self) {
                if let Some(proc) = self.0.take() {
                    HexService::retire_process_async(proc);
                }
            }
        }

        let mut process = ProcessGuard(Some(
            OwnedProcess::spawn(&mut command).map_err(|_| HexError::Failed)?,
        ));
        let pid = process.0.as_ref().unwrap().id();
        let stdout = process
            .0
            .as_mut()
            .unwrap()
            .take_stdout()
            .ok_or(HexError::Failed)?;
        // Drain stderr so the child never blocks on a full pipe.
        if let Some(mut stderr) = process.0.as_mut().unwrap().take_stderr() {
            let _ = std::thread::Builder::new()
                .name("rune-hex-stderr".into())
                .spawn(move || {
                    let _ = io::copy(&mut stderr, &mut io::sink());
                });
        }

        let (ready_tx, ready_rx) = codenomad_client::bounded(1);
        let model = install.model.clone();
        std::thread::Builder::new()
            .name("rune-hex-stdout".into())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                let mut line = Vec::new();
                let res = match (&mut reader).take(2049).read_until(b'\n', &mut line) {
                    Ok(_) if line.last() == Some(&b'\n') => {
                        Endpoint::from_ready(&line, pid, &model)
                    }
                    _ => Err(HexError::Failed),
                };
                let _ = ready_tx.try_send(res);
                let _ = io::copy(&mut reader, &mut io::sink());
            })
            .map_err(|_| HexError::Failed)?;

        let endpoint = match super::super::cancellable_or_shutdown(
            cancelled,
            tokio::time::timeout(STARTUP_TIMEOUT, ready_rx.recv()),
        )
        .await
        {
            None => return Err(HexError::Cancelled),
            Some(Ok(Ok(Ok(ep)))) => ep,
            Some(_) => return Err(HexError::Failed),
        };

        if let Err(err) = endpoint
            .health(&install.version, STARTUP_TIMEOUT, cancelled)
            .await
        {
            return Err(if matches!(err, HexError::Cancelled) {
                HexError::Cancelled
            } else {
                HexError::Failed
            });
        }
        // Prewarm with canonical 1-sample silence so Hex loads the model immediately.
        if let Err(err) = endpoint
            .transcribe(
                super::super::wav::HEX_PREWARM_SILENCE.to_vec(),
                TRANSCRIBE_TIMEOUT,
                cancelled,
            )
            .await
        {
            return Err(if matches!(err, HexError::Cancelled) {
                HexError::Cancelled
            } else {
                HexError::Failed
            });
        }

        if super::super::is_shutting_down() {
            return Err(HexError::Cancelled);
        }
        if !snapshot.unchanged() || self.generation.load(Ordering::Acquire) != generation {
            return Err(HexError::Unavailable);
        }

        let log = install
            .support
            .join("logs")
            .join(format!("embedded-{pid}.ndjson"));
        let running = RunningInstance {
            generation,
            key: install.key.clone(),
            process: process.0.take(),
            log,
            _proxy: proxy,
            endpoint: endpoint.clone(),
            idle_until: Instant::now() + IDLE_TIMEOUT,
        };
        let previous = self.state.lock().unwrap().instance.replace(running);
        Self::retire_async(previous);

        // Background idle watchdog matching Tauri's 180 s idle retirement.
        let shared = self.state.clone();
        let gen_counter = self.generation.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(5)).await;
                let retired = {
                    let mut guard = shared.lock().unwrap();
                    if guard.active_requests > 0 {
                        None
                    } else {
                        match guard.instance.as_mut() {
                            Some(inst) if inst.generation == generation => {
                                if gen_counter.load(Ordering::Acquire) != generation
                                    || inst.expired()
                                {
                                    gen_counter.fetch_add(1, Ordering::AcqRel);
                                    guard.instance.take()
                                } else {
                                    None
                                }
                            }
                            _ => return,
                        }
                    }
                };
                if let Some(inst) = retired {
                    Self::retire_async(Some(inst));
                    return;
                }
            }
        });

        Ok(endpoint)
    }
}

impl Drop for HexService {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_running_instance(generation: u64) -> RunningInstance {
        let proxy = RejectProxy::start().expect("reject proxy");
        let token = format!("hex_{}", "a".repeat(64));
        let ready = format!(
            r#"{{"type":"ready","apiVersion":"2","pid":1,"url":"http://127.0.0.1:12345","token":"{token}"}}"#
        );
        let endpoint = Endpoint::from_ready(ready.as_bytes(), 1, "parakeet_v3").expect("endpoint");
        RunningInstance {
            generation,
            key: "plan-1".into(),
            process: None,
            log: PathBuf::from("nonexistent-hex-test.ndjson"),
            _proxy: proxy,
            endpoint,
            idle_until: Instant::now() + IDLE_TIMEOUT,
        }
    }

    /// Answers each recording with a 500 once `release` sends, reporting its arrival.
    fn failing_hex(
        arrived: std::sync::mpsc::Sender<()>,
        release: std::sync::mpsc::Receiver<()>,
    ) -> Endpoint {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let _ = stream.read(&mut [0; 4096]);
                let _ = arrived.send(());
                let _ = release.recv();
                let _ = std::io::Write::write_all(
                    &mut stream,
                    b"HTTP/1.1 500 Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
            }
        });
        let token = format!("hex_{}", "a".repeat(64));
        let ready = format!(
            r#"{{"type":"ready","apiVersion":"2","pid":1,"url":"http://127.0.0.1:{port}","token":"{token}"}}"#
        );
        Endpoint::from_ready(ready.as_bytes(), 1, "parakeet_v3").unwrap()
    }

    #[test]
    fn a_failed_preview_keeps_hex_running_and_a_cancelled_caller_keeps_the_turn() {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(failed_preview_then_cancelled_caller());
    }

    async fn failed_preview_then_cancelled_caller() {
        let (arrived_tx, arrived) = std::sync::mpsc::channel();
        let (release, release_rx) = std::sync::mpsc::channel();
        let svc = Arc::new(HexService::default());
        svc.generation.store(1, Ordering::Release);
        let mut instance = fixture_running_instance(1);
        instance.endpoint = failing_hex(arrived_tx, release_rx);
        svc.state.lock().unwrap().instance = Some(instance);
        let installation = HexInstallation {
            executable: PathBuf::from("unused"),
            support: PathBuf::from("unused"),
            key: "plan-1".into(),
            version: "1".into(),
            model: "parakeet_v3".into(),
            files: Vec::new(),
            directories: Vec::new(),
            verified_artifacts: Vec::new(),
            #[cfg(target_os = "macos")]
            mac_app: None,
            args_override: None,
        };

        release.send(()).unwrap();
        let failed = svc.preview(installation, vec![0; 46], || true).await;
        assert_eq!(failed, Err(HexError::Failed));
        assert!(svc.state.lock().unwrap().instance.is_some());
        arrived.recv_timeout(Duration::from_secs(30)).unwrap();

        // The caller gives up while Hex still computes: the next recording waits its turn.
        let endpoint = svc
            .state
            .lock()
            .unwrap()
            .instance
            .as_ref()
            .unwrap()
            .endpoint
            .clone();
        let (cancel, cancelled) = codenomad_client::bounded::<()>(1);
        let first = tokio::spawn({
            let (svc, endpoint) = (svc.clone(), endpoint.clone());
            async move { svc.ask(endpoint, vec![0; 46], &cancelled, || true).await }
        });
        arrived.recv_timeout(Duration::from_secs(30)).unwrap();
        cancel.close();
        assert_eq!(first.await.unwrap(), Err(HexError::Cancelled));
        let second = tokio::spawn({
            let svc = svc.clone();
            async move {
                let (_keep, never) = codenomad_client::bounded(1);
                svc.ask(endpoint, vec![0; 46], &never, || true).await
            }
        });
        assert!(arrived.recv_timeout(Duration::from_millis(200)).is_err());
        release.send(()).unwrap();
        arrived.recv_timeout(Duration::from_secs(30)).unwrap();
        release.send(()).unwrap();
        assert_eq!(second.await.unwrap(), Err(HexError::Failed));
    }

    #[test]
    fn retire_if_idle_stops_immediately_when_idle_and_defers_while_active() {
        let svc = HexService::default();
        svc.generation.store(1, Ordering::Release);
        svc.state.lock().unwrap().instance = Some(fixture_running_instance(1));

        // While a transcription is in flight, retire_if_idle must defer without killing or bumping generation.
        let active = svc.enter_request();
        svc.retire_if_idle();
        {
            let guard = svc.state.lock().unwrap();
            assert!(guard.instance.is_some());
            assert!(guard.retire_when_idle);
        }
        assert_eq!(svc.generation.load(Ordering::Acquire), 1);

        // Once the active transcription finishes, dropping its guard retires the instance immediately.
        drop(active);
        {
            let guard = svc.state.lock().unwrap();
            assert!(guard.instance.is_none());
            assert!(!guard.retire_when_idle);
        }
        assert_eq!(svc.generation.load(Ordering::Acquire), 2);

        // When already idle, retire_if_idle retires the instance immediately.
        svc.state.lock().unwrap().instance = Some(fixture_running_instance(2));
        svc.retire_if_idle();
        assert!(svc.state.lock().unwrap().instance.is_none());
        assert_eq!(svc.generation.load(Ordering::Acquire), 3);
    }

    #[test]
    fn retire_if_idle_during_prewarm_defers_until_done_and_cancel_retire_keeps_service_warm() {
        let svc = HexService::default();
        svc.generation.store(1, Ordering::Release);

        // Prewarm in flight: instance is not installed yet, but active_requests == 1.
        let active = svc.enter_request();
        svc.retire_if_idle();
        assert_eq!(svc.generation.load(Ordering::Acquire), 1);
        assert!(svc.state.lock().unwrap().retire_when_idle);

        // Prewarm finishes and publishes the running instance while generation stayed valid.
        svc.state.lock().unwrap().instance = Some(fixture_running_instance(1));
        assert!(svc.state.lock().unwrap().instance.is_some());

        // Completing the request retires the freshly prewarmed instance.
        drop(active);
        assert!(svc.state.lock().unwrap().instance.is_none());
        assert_eq!(svc.generation.load(Ordering::Acquire), 2);

        // Re-selecting Hex before the active request completes cancels deferred retirement.
        svc.state.lock().unwrap().instance = Some(fixture_running_instance(2));
        let active = svc.enter_request();
        svc.retire_if_idle();
        svc.cancel_retire();
        drop(active);
        assert!(svc.state.lock().unwrap().instance.is_some());
        assert_eq!(svc.generation.load(Ordering::Acquire), 2);
    }
}
