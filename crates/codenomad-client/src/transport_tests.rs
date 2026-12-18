//! Isolated loopback fixtures exercise the async transport through real HTTP bytes.
mod http_and_sse;
mod live_text_bounds;
mod prompt_http_errors;
mod queued_prompt_lifecycle;
mod queued_prompt_revocation;
mod resident_limit_resync;
mod stream_gaps_and_reconnect;

use crate::recovery::Input;
use serde_json::json;
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::mpsc,
    thread,
    time::Duration,
};

struct Server {
    address: String,
    stop: Option<mpsc::Sender<()>>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Server {
    fn start(body: Vec<u8>, streaming: bool) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let (stop, stopped) = mpsc::channel();
        let worker = thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            let mut socket = loop {
                if stopped.try_recv().is_ok() || std::time::Instant::now() >= deadline {
                    return;
                }
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2))
                    }
                    Err(error) => panic!("fixture accept failed: {error}"),
                }
            };
            // Accepted sockets inherit nonblocking mode on Windows. The fixture
            // reads complete HTTP headers on this owned worker before replying.
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            socket
                .set_write_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut request = Vec::new();
            let mut byte = [0];
            while !request.ends_with(b"\r\n\r\n") && request.len() < 16384 {
                if socket.read(&mut byte).unwrap_or(0) == 0 {
                    return;
                }
                request.push(byte[0]);
            }
            let length = String::from_utf8_lossy(&request)
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                .and_then(|(_, value)| value.trim().parse::<usize>().ok())
                .unwrap_or_default();
            assert!(length <= 16384, "fixture request body exceeds its bound");
            if socket.read_exact(&mut vec![0; length]).is_err() {
                return;
            }
            let header = if streaming {
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n"
                    .to_owned()
            } else {
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
            };
            if socket.write_all(header.as_bytes()).is_err() {
                return;
            }
            // Byte-sized writes force UTF-8 and SSE framing across transport boundaries.
            if streaming {
                for part in body.chunks(3) {
                    if socket.write_all(part).is_err() {
                        return;
                    }
                }
                let _ = socket.flush();
                let _ = stopped.recv_timeout(Duration::from_secs(5));
            } else {
                let _ = socket.write_all(&body);
            }
        });
        Self {
            address,
            stop: Some(stop),
            worker: Some(worker),
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.stop.take().unwrap().send(());
        self.worker.take().unwrap().join().unwrap();
    }
}

fn run(test: impl std::future::Future<Output = ()>) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(test)
}

async fn next(receiver: &crate::Receiver<Input>) -> Input {
    tokio::time::timeout(Duration::from_secs(2), receiver.recv())
        .await
        .expect("transport deadline")
        .unwrap()
}

fn event(workspace: &str, session: &str) -> String {
    format!(
        "data: {}\r\n\r\n",
        json!({"instanceId":workspace,"type":"instance.event","event":{
        "type":"session.text.delta","data":{"sessionID":session,"assistantMessageID":"reply", "delta":"été 🦀"}}})
    )
}
