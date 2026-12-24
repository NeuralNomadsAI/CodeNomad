//! Keeps a window attached to the local server. A thread watches `<data>/runtime.json` and
//! `server.lock`; the window then attaches again by the launch path. A server is started only
//! when one died and left its record: a deliberate stop (Quit Completely, an update, a signal)
//! removes it.

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use super::{
    LaunchConfig, ManagedRenewal,
    detached::{self, RenewedSession},
    runtime,
};
use crate::platform::boot::ServerSignals;

const TICK: Duration = Duration::from_millis(500);
/// The Windows setup ends a server and its windows together: a window must not restart it first.
const DEAD_SETTLE: Duration = Duration::from_millis(1500);
/// Waits before each start; a server that keeps dying is then left to Retry.
const STARTS: [Duration; 3] = [
    Duration::ZERO,
    Duration::from_secs(3),
    Duration::from_secs(10),
];
const START_MEMORY: Duration = Duration::from_secs(120);

#[derive(Default)]
struct Watch {
    dead_since: Option<Instant>,
    reported: Option<(String, bool)>,
}

impl Watch {
    /// `server` is the published start and whether it runs. True once per server the window must
    /// attach to again: another one runs, or the published one died.
    fn changed(&mut self, attached: &str, server: Option<(&str, bool)>, now: Instant) -> bool {
        let Some((start_id, alive)) = server else {
            // Stopped on purpose, or restarting itself: wait for the next record.
            self.dead_since = None;
            return false;
        };
        if alive {
            self.dead_since = None;
            if start_id == attached {
                return false;
            }
        } else if now.duration_since(*self.dead_since.get_or_insert(now)) < DEAD_SETTLE {
            return false;
        }
        let report = Some((start_id.to_owned(), alive));
        if self.reported == report {
            return false;
        }
        self.reported = report;
        true
    }
}

pub(crate) struct Reattach {
    config: LaunchConfig,
    data_dir: PathBuf,
    /// `startId` of the server the window holds a session with.
    attached: Mutex<String>,
    starts: Mutex<Vec<Instant>>,
    signals: Arc<ServerSignals>,
}

impl Reattach {
    pub(crate) fn new(
        config: LaunchConfig,
        data_dir: PathBuf,
        start_id: String,
        signals: Arc<ServerSignals>,
    ) -> Self {
        Self {
            config,
            data_dir,
            attached: Mutex::new(start_id),
            starts: Mutex::default(),
            signals,
        }
    }

    /// Raises `signals.changed` and wakes the window until `stopping`.
    pub(crate) fn watch(self: &Arc<Self>, stopping: Arc<AtomicBool>, wake: rune::Waker) {
        let this = self.clone();
        let _ = std::thread::Builder::new()
            .name("codenomad-server-watch".into())
            .spawn(move || {
                let mut watch = Watch::default();
                while !stopping.load(Ordering::SeqCst) {
                    std::thread::sleep(TICK);
                    let server = runtime::read_verified(&this.data_dir).map(|record| {
                        let alive = runtime::is_server_lock_held(&this.data_dir);
                        (record.start_id, alive)
                    });
                    let attached = this.attached.lock().unwrap().clone();
                    let server = server.as_ref().map(|(id, alive)| (id.as_str(), *alive));
                    if watch.changed(&attached, server, Instant::now()) {
                        this.signals.changed.store(true, Ordering::SeqCst);
                        wake();
                    }
                }
            });
    }

    /// A session with the server that runs now, after starting one if it died. Blocking.
    pub(crate) fn session(
        &self,
        stopping: &AtomicBool,
    ) -> (ManagedRenewal, Option<RenewedSession>) {
        let (mut outcome, mut session) = detached::renew_session(&self.data_dir);
        if matches!(outcome, ManagedRenewal::Transient) {
            if !self.revive(stopping) {
                return (ManagedRenewal::Unavailable, None);
            }
            (outcome, session) = detached::renew_session(&self.data_dir);
        }
        if let Some(session) = &session {
            let mut attached = self.attached.lock().unwrap();
            if *attached != session.start_id {
                attached.clone_from(&session.start_id);
                self.signals.replaced.store(true, Ordering::SeqCst);
            }
        }
        (outcome, session)
    }

    pub(crate) fn data_dir(&self) -> &std::path::Path {
        &self.data_dir
    }

    pub(crate) fn forget_starts(&self) {
        self.starts.lock().unwrap().clear();
    }

    /// Waits for the server to answer, starting one when none holds the profile. False after a
    /// deliberate stop, or once the starts are spent.
    fn revive(&self, stopping: &AtomicBool) -> bool {
        let stopped =
            || stopping.load(Ordering::SeqCst) || runtime::read_verified(&self.data_dir).is_none();
        loop {
            if stopped() {
                return false;
            }
            if !runtime::is_server_lock_held(&self.data_dir) {
                let Some(wait) = self.next_start() else {
                    return false;
                };
                let until = Instant::now() + wait;
                while Instant::now() < until && !stopped() {
                    std::thread::sleep(Duration::from_millis(100));
                }
                if stopped() {
                    return false;
                }
            }
            // The launch path: joins a server another window started meanwhile.
            if detached::rejoin(&self.config, stopping).is_ok() {
                return true;
            }
            if runtime::is_server_lock_held(&self.data_dir) {
                return false;
            }
        }
    }

    fn next_start(&self) -> Option<Duration> {
        let mut starts = self.starts.lock().unwrap();
        starts.retain(|at| at.elapsed() < START_MEMORY);
        let wait = STARTS.get(starts.len()).copied()?;
        starts.push(Instant::now() + wait);
        Some(wait)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::{Ipv4Addr, TcpListener},
    };

    #[test]
    fn a_replaced_or_dead_server_is_reported_once_and_a_stopped_one_never() {
        let mut watch = Watch::default();
        let now = Instant::now();
        let later = now + DEAD_SETTLE;
        assert!(!watch.changed("a", Some(("a", true)), now));
        // Quit Completely, an update, a signal: the record is gone.
        assert!(!watch.changed("a", None, later));
        // Killed: reported once it has stayed so.
        assert!(!watch.changed("a", Some(("a", false)), now));
        assert!(watch.changed("a", Some(("a", false)), later));
        assert!(!watch.changed("a", Some(("a", false)), later));
        // Replaced, on whatever port.
        assert!(watch.changed("a", Some(("b", true)), later));
        assert!(!watch.changed("a", Some(("b", true)), later));
        assert!(!watch.changed("b", Some(("b", true)), later));
    }

    fn window(data_dir: &std::path::Path) -> (Reattach, Arc<ServerSignals>) {
        let config = LaunchConfig::explicit(
            std::env::current_exe().unwrap(),
            data_dir.to_path_buf(),
            data_dir.join("config.yaml"),
            "stable",
            Default::default(),
        )
        .unwrap();
        let signals = Arc::new(ServerSignals::default());
        let window = Reattach::new(config, data_dir.to_path_buf(), "a".into(), signals.clone());
        (window, signals)
    }

    #[test]
    fn two_windows_join_the_replacement_and_neither_starts_a_stopped_server() {
        let dir = std::env::temp_dir().join(format!("codenomad-reattach-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (first, first_signals) = window(&dir);
        let (second, second_signals) = window(&dir);
        let never = AtomicBool::new(false);

        assert!(matches!(
            first.session(&never).0,
            ManagedRenewal::Unavailable
        ));
        assert!(first.starts.lock().unwrap().is_empty());

        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let record = serde_json::json!({
            "version": 1, "pid": std::process::id(), "startId": "b",
            "url": format!("http://127.0.0.1:{port}"), "serverId": "srv",
            "serverVersion": "1.0.0", "cookieName": "codenomad_session", "attachToken": "tok",
        });
        std::fs::write(
            dir.join(runtime::RUNTIME_FILE),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = stream.read(&mut [0u8; 1024]).unwrap();
                stream
                    .write_all(b"HTTP/1.1 200 OK\r\nSet-Cookie: codenomad_session=s; HttpOnly\r\nContent-Length: 2\r\n\r\n{}")
                    .unwrap();
            }
        });

        for (window, signals) in [(&first, &first_signals), (&second, &second_signals)] {
            assert!(matches!(
                window.session(&never).0,
                ManagedRenewal::Renewed(_)
            ));
            assert!(signals.replaced.load(Ordering::SeqCst));
            assert!(window.starts.lock().unwrap().is_empty());
        }
        server.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
