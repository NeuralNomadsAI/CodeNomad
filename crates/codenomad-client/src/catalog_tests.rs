mod device_and_extensions;
mod regressions;
mod session_binding_and_creation;
mod session_pages_and_active;
mod session_search;
mod workspace_lifecycle;

use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

struct Reply {
    request: String,
    body: Option<Value>,
    status: u16,
    response: Vec<u8>,
}
fn reply(request: &str, body: Option<Value>, status: u16, response: Value) -> Reply {
    Reply {
        request: request.into(),
        body,
        status,
        response: serde_json::to_vec(&response).unwrap(),
    }
}
struct Server {
    address: String,
    stop: mpsc::Sender<()>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Server {
    fn start(replies: Vec<Reply>) -> Self {
        Self::start_delayed(replies, Duration::ZERO)
    }

    fn start_delayed(replies: Vec<Reply>, delay: Duration) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let (stop, stopped) = mpsc::channel();
        let worker = thread::spawn(move || {
            let mut withheld = vec![];
            for reply in replies {
                let deadline = Instant::now() + Duration::from_secs(5);
                let mut socket = loop {
                    if stopped.try_recv().is_ok() {
                        return;
                    }
                    assert!(
                        Instant::now() < deadline,
                        "missing catalogue request {}",
                        reply.request
                    );
                    match listener.accept() {
                        Ok((socket, _)) => break socket,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(2))
                        }
                        Err(error) => panic!("fixture accept: {error}"),
                    }
                };
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                socket
                    .set_write_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut bytes = vec![];
                while !bytes.ends_with(b"\r\n\r\n") {
                    assert!(bytes.len() < 16384);
                    let mut byte = [0];
                    socket.read_exact(&mut byte).unwrap();
                    bytes.push(byte[0]);
                }
                let headers = String::from_utf8(bytes).unwrap();
                assert_eq!(
                    headers.lines().next().unwrap(),
                    format!("{} HTTP/1.1", reply.request)
                );
                let length = headers
                    .lines()
                    .find_map(|line| {
                        line.split_once(':')
                            .filter(|(key, _)| key.eq_ignore_ascii_case("content-length"))
                            .map(|(_, value)| value.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                assert!(length <= 16384);
                let mut body = vec![0; length];
                socket.read_exact(&mut body).unwrap();
                assert_eq!(
                    (!body.is_empty()).then(|| serde_json::from_slice::<Value>(&body).unwrap()),
                    reply.body
                );
                if reply.status == 0 {
                    withheld.push(socket);
                    continue;
                }
                if !delay.is_zero() {
                    thread::sleep(delay);
                }
                let response = if reply.status == 204 {
                    &[][..]
                } else {
                    &reply.response
                };
                let header = format!(
                    "HTTP/1.1 {} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    reply.status,
                    response.len()
                );
                if socket.write_all(header.as_bytes()).is_ok() {
                    let _ = socket.write_all(response);
                }
            }
        });
        Self {
            address,
            stop,
            worker: Some(worker),
        }
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(worker) = self.worker.take() {
            worker.join().unwrap();
        }
    }
}
fn run(test: impl std::future::Future<Output = ()>) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(test)
}
fn project(id: &str, claim: &str) -> Value {
    json!({"id":id,"location":{"directory":"/trial"},"requestId":claim})
}

fn trial_workspace() -> crate::catalog::Project {
    crate::catalog::Project {
        id: "ws".into(),
        path: "/trial".into(),
        temporary: false,
    }
}
