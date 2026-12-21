use crate::backend::Backend;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

mod control_tests;
mod form_decode_tests;
mod forms_reconcile_tests;
mod pending_scan_tests;
mod pending_split_tests;
mod permission_review_v2_tests;
mod permissions_tests;
mod saved_permissions_tests;

pub(super) fn test_backend(addr: std::net::SocketAddr, session: &str) -> Backend {
    let mut backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
    backend.workspace = "ws1".into();
    backend.session = session.into();
    backend.session_directory = Some("/repo".into());
    backend
}

pub(super) struct StopGate {
    stopped: Mutex<bool>,
    changed: Condvar,
}

impl StopGate {
    pub(super) fn new() -> Self {
        Self {
            stopped: Mutex::new(false),
            changed: Condvar::new(),
        }
    }
    pub(super) fn wait(&self, timeout: Duration) {
        let guard = self.stopped.lock().unwrap();
        if !*guard {
            let _ = self.changed.wait_timeout_while(guard, timeout, |s| !*s);
        }
    }
    pub(super) fn stop(&self) {
        *self.stopped.lock().unwrap() = true;
        self.changed.notify_all();
    }
}

pub(super) fn read_http_request_line(stream: &mut TcpStream) -> Option<String> {
    let mut bytes = Vec::with_capacity(512);
    let mut chunk = [0u8; 512];
    while !bytes.windows(4).any(|w| w == b"\r\n\r\n") && bytes.len() < 16_384 {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => bytes.extend_from_slice(&chunk[..n]),
        }
    }
    if bytes.is_empty() {
        return None;
    }
    String::from_utf8_lossy(&bytes)
        .lines()
        .next()
        .map(str::to_owned)
}

pub(super) struct TestServer {
    pub(super) addr: std::net::SocketAddr,
    stop: Arc<AtomicBool>,
    gate: Arc<StopGate>,
    accept_thread: Option<std::thread::JoinHandle<()>>,
    workers: Arc<Mutex<Vec<std::thread::JoinHandle<()>>>>,
}

impl TestServer {
    pub(super) fn spawn(
        handler: impl Fn(String, &StopGate) -> String + Send + Sync + 'static,
    ) -> Self {
        Self::spawn_with_status(move |line, gate| ("200 OK", handler(line, gate)))
    }

    pub(super) fn spawn_with_status(
        handler: impl Fn(String, &StopGate) -> (&'static str, String) + Send + Sync + 'static,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_accept = stop.clone();
        let gate = Arc::new(StopGate::new());
        let gate_accept = gate.clone();
        let handler = Arc::new(handler);
        let workers = Arc::new(Mutex::new(Vec::new()));
        let workers_accept = workers.clone();
        let accept_thread = std::thread::spawn(move || {
            while !stop_accept.load(Ordering::SeqCst) {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                if stop_accept.load(Ordering::SeqCst) {
                    break;
                }
                let handler = handler.clone();
                let gate = gate_accept.clone();
                let worker = std::thread::spawn(move || {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let Some(line) = read_http_request_line(&mut stream) else {
                        return;
                    };
                    let (status, body) = handler(line, &gate);
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                });
                workers_accept.lock().unwrap().push(worker);
            }
        });
        Self {
            addr,
            stop,
            gate,
            accept_thread: Some(accept_thread),
            workers,
        }
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.gate.stop();
        let _ = TcpStream::connect(self.addr);
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
        let workers = std::mem::take(&mut *self.workers.lock().unwrap());
        for worker in workers {
            let _ = worker.join();
        }
    }
}

pub(super) fn read_http_head(stream: &mut TcpStream) -> Option<String> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    loop {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.len() >= 65_536 {
            break;
        }
    }
    (!buf.is_empty()).then(|| String::from_utf8_lossy(&buf).into_owned())
}
