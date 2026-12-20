//! Deterministic loopback tests for session inbox contract and authoritative row ordering.
use crate::{backend::Backend, transport::Event};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    io::{Read, Write},
    net::TcpListener,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    thread,
    time::Duration,
};

mod contract;
mod delivery;
mod fencing;
mod reconciliation;

fn run(test: impl std::future::Future<Output = ()>) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(test)
}

#[derive(Clone)]
struct FixtureState {
    rows: Vec<Value>,
    inbox: Vec<Value>,
    inbox_status: u16,
    patch_status: u16,
    delete_status: u16,
    running: bool,
    page_calls: usize,
    inbox_calls: usize,
    mutations: Vec<(String, String, Value)>,
    sse_queue: VecDeque<String>,
    finish_on_reconnect: Option<Vec<Value>>,
    sse_connections: usize,
    older_cursor: Option<Value>,
    newer_cursor: Option<Value>,
    hold_inbox: Option<(Arc<AtomicBool>, Arc<AtomicBool>)>,
    blocked_window_count: usize,
}

impl FixtureState {
    fn new(rows: Vec<Value>, inbox: Vec<Value>) -> Self {
        Self {
            rows,
            inbox,
            inbox_status: 200,
            patch_status: 200,
            delete_status: 204,
            running: true,
            page_calls: 0,
            inbox_calls: 0,
            mutations: Vec::new(),
            sse_queue: VecDeque::new(),
            finish_on_reconnect: None,
            sse_connections: 0,
            older_cursor: None,
            newer_cursor: None,
            hold_inbox: None,
            blocked_window_count: 0,
        }
    }

    fn emit_native(&mut self, event: Value) {
        let envelope = json!({
            "type": "instance.event",
            "instanceId": "ws",
            "event": event,
        });
        self.sse_queue.push_back(format!("data: {envelope}\n\n"));
    }
}

struct LoopbackServer {
    address: String,
    state: Arc<Mutex<FixtureState>>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl LoopbackServer {
    fn start(initial: FixtureState) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(initial));
        let stop = Arc::new(AtomicBool::new(false));
        let worker_state = state.clone();
        let worker_stop = stop.clone();
        let handle = thread::spawn(move || {
            let mut workers = Vec::new();
            while !worker_stop.load(SeqCst) {
                match listener.accept() {
                    Ok((socket, _)) => {
                        let st = worker_state.clone();
                        let sp = worker_stop.clone();
                        workers.push(thread::spawn(move || serve_socket(socket, st, sp)));
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
            for worker in workers {
                let _ = worker.join();
            }
        });
        Self {
            address,
            state,
            stop,
            handle: Some(handle),
        }
    }

    fn backend(&self) -> Backend {
        let mut backend = Backend::unauthenticated(&self.address).unwrap();
        backend.workspace = "ws".into();
        backend.session = "ses".into();
        backend
    }
}

impl Drop for LoopbackServer {
    fn drop(&mut self) {
        self.stop.store(true, SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn serve_socket(
    mut socket: std::net::TcpStream,
    state: Arc<Mutex<FixtureState>>,
    stop: Arc<AtomicBool>,
) {
    let _ = socket.set_nonblocking(false);
    let _ = socket.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = socket.set_write_timeout(Some(Duration::from_secs(2)));
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") && head.len() < 16384 {
        if socket.read(&mut byte).unwrap_or(0) == 0 {
            return;
        }
        head.push(byte[0]);
    }
    let header_str = String::from_utf8_lossy(&head);
    let first_line = header_str.lines().next().unwrap_or_default();
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_owned();
    let path = parts.next().unwrap_or_default().to_owned();
    let content_len = header_str
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.trim().parse::<usize>().ok())
        .unwrap_or(0);
    let mut body_bytes = vec![0u8; content_len];
    if content_len > 0 && socket.read_exact(&mut body_bytes).is_err() {
        return;
    }
    if path.starts_with("/api/events") {
        // Publish the silent delivery before advertising the new stream as connected.
        {
            let mut st = state.lock().unwrap();
            st.sse_connections += 1;
            if let Some(rows) = st.finish_on_reconnect.take() {
                st.rows = rows;
                st.inbox.clear();
                st.running = false;
            }
        }
        let header =
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
        if socket.write_all(header.as_bytes()).is_err() {
            return;
        }
        let connected = format!(
            "data: {}\n\n",
            json!({"type":"instance.eventStatus","instanceId":"ws","status":"connected"})
        );
        if socket.write_all(connected.as_bytes()).is_err() || socket.flush().is_err() {
            return;
        }
        while !stop.load(SeqCst) {
            let (frame, drop_now) = {
                let mut st = state.lock().unwrap();
                (st.sse_queue.pop_front(), st.finish_on_reconnect.is_some())
            };
            if let Some(frame) = frame {
                if socket.write_all(frame.as_bytes()).is_err() || socket.flush().is_err() {
                    return;
                }
            }
            if drop_now {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        return;
    }

    let (status, payload) = {
        let mut st = state.lock().unwrap();
        if method == "POST" && path == "/api/workspaces/ws/session-history/window" {
            st.page_calls += 1;
            if st.blocked_window_count > 0 {
                st.blocked_window_count -= 1;
                (
                    200,
                    json!({
                        "status": "blocked",
                        "reason": "unavailable",
                    }),
                )
            } else {
                let body: Value = serde_json::from_slice(&body_bytes).unwrap_or(Value::Null);
                let target = &body["target"];
                let (older, newer) = if target["kind"] == "before" {
                    (
                        None,
                        Some(
                            json!({"kind":"after","messageID":st.rows.last().and_then(|r| r["id"].as_str()).unwrap_or("m1")}),
                        ),
                    )
                } else {
                    (st.older_cursor.clone(), st.newer_cursor.clone())
                };
                (
                    200,
                    json!({
                        "status": "window",
                        "messages": st.rows,
                        "older": older,
                        "newer": newer,
                        "latest": newer.is_none(),
                    }),
                )
            }
        } else if method == "GET" && path == "/workspaces/ws/instance/api/session/ses" {
            let (busy, idle) = if st.running { (20, 10) } else { (10, 20) };
            (
                200,
                json!({"data":{"id":"ses","time":{"busy":busy,"idle":idle}}}),
            )
        } else if method == "GET" && path == "/workspaces/ws/instance/api/session/ses/inbox" {
            st.inbox_calls += 1;
            let hold = st.hold_inbox.take();
            let reply_status = st.inbox_status;
            let reply_inbox = st.inbox.clone();
            drop(st);
            if let Some((entered, release)) = hold {
                entered.store(true, SeqCst);
                let deadline = std::time::Instant::now() + Duration::from_secs(4);
                while !release.load(SeqCst)
                    && !stop.load(SeqCst)
                    && std::time::Instant::now() < deadline
                {
                    thread::sleep(Duration::from_millis(5));
                }
            }
            if reply_status == 200 {
                (200, json!({"data": reply_inbox}))
            } else {
                (reply_status, json!({"error": "unavailable"}))
            }
        } else if method == "PATCH"
            && path.starts_with("/workspaces/ws/instance/api/session/ses/inbox/")
        {
            let body: Value = serde_json::from_slice(&body_bytes).unwrap_or(Value::Null);
            st.mutations.push((method.clone(), path.clone(), body));
            (st.patch_status, json!({"ok": st.patch_status < 300}))
        } else if method == "DELETE"
            && path.starts_with("/workspaces/ws/instance/api/session/ses/inbox/")
        {
            st.mutations
                .push((method.clone(), path.clone(), Value::Null));
            (st.delete_status, Value::Null)
        } else {
            (404, json!({"error": "not found"}))
        }
    };
    let text = if status == 204 {
        String::new()
    } else {
        payload.to_string()
    };
    let response = format!(
        "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
        text.len()
    );
    let _ = socket.write_all(response.as_bytes());
}

fn user_json(id: &str, text: &str) -> Value {
    json!({"id": id, "type": "user", "text": text})
}

fn assistant_json(id: &str, text: &str, completed: bool) -> Value {
    if completed {
        json!({"id": id, "type": "assistant", "time": {"completed": 1}, "content": [{"type":"text","text":text}]})
    } else {
        json!({"id": id, "type": "assistant", "content": [{"type":"text","text":text}]})
    }
}

fn inbox_json(id: &str, delivery: &str, text: &str) -> Value {
    json!({"id": id, "type": "user", "delivery": delivery, "payload": {"text": text}})
}

async fn recv_reader(
    events: &crate::Receiver<(u64, u64, Event)>,
    mut accept: impl FnMut(u64, Event) -> bool,
) {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let (generation, _conn, event) = events.recv().await.unwrap();
            if accept(generation, event) {
                break;
            }
        }
    })
    .await
    .expect("timed out waiting for reader event");
}
