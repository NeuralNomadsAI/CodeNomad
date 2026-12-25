use crate::State;
use rune::Runtime;
use std::{
    io::{Read, Write},
    net::TcpListener,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

mod attestation_and_sidecars;
mod connect_and_links;
mod device_approval;
mod qr_scan;

static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempStoreDir(PathBuf);

impl TempStoreDir {
    fn new() -> Self {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("cn-rune-pairing-e2e-{}-{seq}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempStoreDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone, Debug)]
struct RecordedRequest {
    method: String,
    path: String,
    origin: Option<String>,
    cookie: Option<String>,
    body: String,
}

const DROP_BEFORE_HEADERS: &str = "";
const DROP_DURING_BODY: &str = "drop during body";

struct MockServer {
    base: String,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl MockServer {
    fn start(
        handler: impl Fn(&RecordedRequest) -> (&'static str, Vec<(String, String)>, String)
        + Send
        + Sync
        + 'static,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let req_log = requests.clone();
        let stop_flag = stop.clone();
        let handler = Arc::new(handler);

        let handle = std::thread::spawn(move || {
            while !stop_flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let Some(req) = read_http_request(&mut stream) else {
                            continue;
                        };
                        req_log.lock().unwrap().push(req.clone());
                        let (status, extra_headers, body) = handler(&req);
                        if status == DROP_BEFORE_HEADERS {
                            continue;
                        }
                        let (status, length) = if status == DROP_DURING_BODY {
                            ("200 OK", body.len() + 1)
                        } else {
                            (status, body.len())
                        };
                        let mut response =
                            format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\n");
                        for (name, value) in extra_headers {
                            response.push_str(&format!("{name}: {value}\r\n"));
                        }
                        response.push_str(&format!(
                            "Content-Length: {length}\r\nConnection: close\r\n\r\n{body}"
                        ));
                        let _ = stream.write_all(response.as_bytes());
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            base: format!("http://{addr}/"),
            requests,
            stop,
            handle: Some(handle),
        }
    }

    fn requests(&self) -> Vec<RecordedRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn read_http_request(stream: &mut std::net::TcpStream) -> Option<RecordedRequest> {
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    let mut header_end = None;
    let mut content_length = 0usize;
    loop {
        let n = stream.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        raw.extend_from_slice(&buf[..n]);
        if header_end.is_none()
            && let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n")
        {
            header_end = Some(pos + 4);
            let head = String::from_utf8_lossy(&raw[..pos]);
            for line in head.lines().skip(1) {
                if let Some((k, v)) = line.split_once(':')
                    && k.trim().eq_ignore_ascii_case("content-length")
                {
                    content_length = v.trim().parse().unwrap_or(0);
                }
            }
        }
        if let Some(end) = header_end
            && raw.len() >= end + content_length
        {
            break;
        }
    }
    let end = header_end?;
    let head = String::from_utf8_lossy(&raw[..end - 4]);
    let mut lines = head.lines();
    let request_line = lines.next()?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?.to_owned();
    let path = parts.next()?.to_owned();
    let mut origin = None;
    let mut cookie = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let k = k.trim();
            let v = v.trim();
            if k.eq_ignore_ascii_case("origin") {
                origin = Some(v.to_owned());
            } else if k.eq_ignore_ascii_case("cookie") {
                cookie = Some(v.to_owned());
            }
        }
    }
    let body =
        String::from_utf8_lossy(&raw[end..(end + content_length).min(raw.len())]).into_owned();
    Some(RecordedRequest {
        method,
        path,
        origin,
        cookie,
        body,
    })
}

fn pump_until(rt: &mut Runtime<State>, predicate: impl Fn(&State) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        rt.frame(0.016);
        if predicate(&rt.state) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let diag = rt.state.screen.launcher().map(|l| {
        format!(
            "connected={}, pending={}, auth_req={}, pw_req={}, error={:?}, addr={:?}",
            l.connection.is_some(),
            l.pending,
            l.authentication_required,
            l.password_required,
            l.error,
            l.address.text
        )
    });
    panic!("timed out waiting for launcher state transition ({diag:?})");
}

fn click_key(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing key {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
}
