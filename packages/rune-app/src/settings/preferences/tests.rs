use super::*;
mod advanced;
mod appearance;
mod behavior;
mod binding;
mod conversation;
mod custom_palettes;
mod events;
mod flush;
mod info;
mod memory;
#[cfg(not(mobile))]
mod missions;
#[cfg(not(mobile))]
mod missions_regressions;
#[cfg(not(mobile))]
mod missions_regressions_depth;
#[cfg(not(mobile))]
mod missions_regressions_events;
#[cfg(not(mobile))]
mod missions_regressions_lifecycle;
mod notifications;
mod opencode;
#[cfg(not(mobile))]
mod providers;
mod quick_recovery;
mod reconciliation;
mod shortcuts;
#[cfg(not(mobile))]
mod speech;
mod tab_shortcuts;
mod transcript;
use codenomad_client::bounded;
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::timeout,
};

fn is_inbox_read(first: &str) -> bool {
    first.starts_with("GET /workspaces/") && first.ends_with("/inbox HTTP/1.1")
}

async fn poll_next_request(prefs: &mut Preferences, listener: &TcpListener) -> Request {
    timeout(Duration::from_secs(30), async {
        loop {
            prefs.poll();
            if let Ok(accepted) = timeout(Duration::from_millis(20), listener.accept()).await {
                let (socket, _) = accepted.unwrap();
                let Some(req) = try_read_request(socket, Duration::from_secs(30)).await else {
                    continue;
                };
                if is_inbox_read(&req.first) {
                    req.reply(200, json!({"data":[]})).await;
                    continue;
                }
                return req;
            }
        }
    })
    .await
    .expect("timed out waiting for expected preferences HTTP request")
}

async fn attest(listener: &TcpListener, backend: &Backend, id: &str) {
    let (out, identity) = bounded(1);
    let backend = backend.clone();
    platform::spawn(async move {
        out.send(backend.attest_server().await).await.unwrap();
    });
    let request = request(listener).await;
    assert_eq!(request.first, "GET /api/meta HTTP/1.1");
    request
        .reply(200, json!({"apiContract":1,"serverId":id}))
        .await;
    assert_eq!(
        timeout(Duration::from_secs(30), identity.recv())
            .await
            .unwrap()
            .unwrap()
            .unwrap(),
        id
    );
}

struct Request {
    socket: tokio::net::TcpStream,
    first: String,
    headers: String,
    body: Value,
}

async fn fixture() -> (TcpListener, Preferences) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let backend = Backend::connect(&format!("http://{}", listener.local_addr().unwrap()), "")
        .await
        .unwrap();
    let mut prefs = Preferences {
        backend: Some(backend),
        ..Preferences::default()
    };
    prefs.fixture();
    (listener, prefs)
}

async fn fixture_atomic() -> (TcpListener, Preferences) {
    let (listener, prefs) = fixture().await;
    prefs
        .backend
        .as_ref()
        .unwrap()
        .client
        .observe_atomic_settings_patches(true);
    (listener, prefs)
}

async fn wait_until(mut check: impl FnMut() -> bool) {
    timeout(Duration::from_secs(30), async {
        while !check() {
            platform::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
}

async fn request(listener: &TcpListener) -> Request {
    request_with_timeout(listener, Duration::from_secs(30)).await
}

async fn request_raw(listener: &TcpListener) -> Request {
    let deadline = Duration::from_secs(30);
    timeout(deadline, async {
        loop {
            let (socket, _) = listener.accept().await.unwrap();
            if let Some(req) = try_read_request(socket, deadline).await {
                return req;
            }
        }
    })
    .await
    .unwrap()
}

async fn request_with_timeout(listener: &TcpListener, deadline: Duration) -> Request {
    timeout(deadline, async {
        loop {
            let (socket, _) = listener.accept().await.unwrap();
            let Some(req) = try_read_request(socket, deadline).await else {
                continue;
            };
            if is_inbox_read(&req.first) {
                req.reply(200, json!({"data":[]})).await;
                continue;
            }
            return req;
        }
    })
    .await
    .unwrap()
}

async fn read_request(socket: tokio::net::TcpStream, deadline: Duration) -> Request {
    try_read_request(socket, deadline)
        .await
        .expect("unexpected EOF reading request")
}

async fn try_read_request(
    mut socket: tokio::net::TcpStream,
    deadline: Duration,
) -> Option<Request> {
    timeout(deadline, async {
        let mut header = Vec::new();
        while !header.ends_with(b"\r\n\r\n") {
            match socket.read_u8().await {
                Ok(byte) => header.push(byte),
                Err(error)
                    if header.is_empty()
                        && matches!(
                            error.kind(),
                            std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset
                        ) =>
                {
                    return None;
                }
                Err(error) => panic!("read_request header failed: {error}"),
            }
            assert!(header.len() < 8192);
        }
        let header = String::from_utf8(header).unwrap();
        let length = header
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().unwrap())
            })
            .unwrap_or_default();
        assert!(length <= 4096);
        let mut body = vec![0; length];
        socket.read_exact(&mut body).await.unwrap();
        Some(Request {
            socket,
            first: header.lines().next().unwrap().into(),
            headers: header,
            body: if length == 0 {
                Value::Null
            } else {
                serde_json::from_slice(&body).unwrap()
            },
        })
    })
    .await
    .unwrap()
}

impl Request {
    async fn reply(mut self, status: u16, data: Value) {
        self.reply_with_headers(status, data, "").await;
    }

    async fn reply_no_content(mut self) {
        self.socket
            .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
    }

    async fn reply_with_headers(&mut self, status: u16, data: Value, headers: &str) {
        let body = data.to_string();
        self.socket.write_all(format!(
            "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}",
            body.len()
        ).as_bytes()).await.unwrap();
    }
}
