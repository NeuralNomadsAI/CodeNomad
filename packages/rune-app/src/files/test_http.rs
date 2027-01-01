use super::{Ui, document::store::Store};
use crate::{backend::Backend, platform::reads::Reads};
use std::{
    future::{Future, poll_fn},
    pin::Pin,
    sync::Arc,
    task::Poll,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

/// Budget for one fixture HTTP stage. This is a hang guard, not a latency
/// assertion: stages poll until progress is made and normally finish in
/// milliseconds, but on a loaded shared builder a single stage can
/// legitimately take far longer in elapsed time. A tight budget flakes
/// there; a genuinely stuck fixture still panics, just later.
const FIXTURE_DEADLINE: Duration = Duration::from_secs(60);

type Reading = Pin<Box<dyn Future<Output = Option<Request>> + Send>>;

pub struct Http {
    listener: TcpListener,
    /// Accepted sockets that have not sent a whole request yet.
    opened: tokio::sync::Mutex<Vec<Reading>>,
    pub backend: Backend,
}
pub struct Request {
    socket: TcpStream,
    pub header: String,
    pub body: serde_json::Value,
}
pub async fn wait<T>(task: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(FIXTURE_DEADLINE, task)
        .await
        .expect("fixture deadline")
}

/// A superseded read can close the socket between the response headers and body.
pub fn expect_reply_or_disconnect(result: std::io::Result<()>) {
    use std::io::ErrorKind::{BrokenPipe, ConnectionAborted, ConnectionReset, NotConnected};
    if let Err(error) = result {
        assert!(
            matches!(
                error.kind(),
                BrokenPipe | ConnectionReset | ConnectionAborted | NotConnected
            ),
            "unexpected fixture write error: {error}"
        );
    }
}

pub fn wake_signal() -> (rune::Waker, Arc<tokio::sync::Notify>) {
    let notify = Arc::new(tokio::sync::Notify::new());
    let signal = Arc::clone(&notify);
    (Arc::new(move || signal.notify_one()), notify)
}

pub async fn settle_until(
    notify: &tokio::sync::Notify,
    label: &str,
    mut poll_done: impl FnMut() -> bool,
) {
    tokio::time::timeout(FIXTURE_DEADLINE, async {
        while !poll_done() {
            notify.notified().await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {label}"));
}

pub fn wake_channel() -> (rune::Waker, std::sync::mpsc::Receiver<()>) {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    (
        Arc::new(move || {
            let _ = tx.try_send(());
        }),
        rx,
    )
}

pub fn wait_woken(
    rx: &std::sync::mpsc::Receiver<()>,
    timeout: Duration,
    label: &str,
    mut poll_done: impl FnMut() -> bool,
) {
    let deadline = std::time::Instant::now() + timeout;
    while !poll_done() {
        let remaining = deadline
            .checked_duration_since(std::time::Instant::now())
            .unwrap_or_else(|| panic!("timed out waiting for {label}"));
        rx.recv_timeout(remaining)
            .unwrap_or_else(|_| panic!("timed out waiting for {label}"));
    }
}
impl Http {
    pub async fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut backend =
            Backend::connect(&format!("http://{}", listener.local_addr().unwrap()), "")
                .await
                .unwrap();
        backend.workspace = "owned".into();
        backend.session = "session".into();
        Self {
            listener,
            opened: Default::default(),
            backend,
        }
    }
    pub fn attested(server_id: &str, capabilities: &[&str]) -> Self {
        let id = server_id.to_owned();
        let caps: Vec<String> = capabilities.iter().map(|&cap| cap.to_owned()).collect();
        crate::platform::block_on(async move {
            let http = Self::new().await;
            let backend = http.backend.clone();
            let attest = tokio::spawn(async move { backend.attest_server().await.unwrap() });
            http.accept()
                .await
                .reply(
                    200,
                    serde_json::json!({
                        "apiContract": 1,
                        "serverId": id,
                        "capabilities": caps,
                    }),
                )
                .await;
            assert_eq!(wait(attest).await.unwrap(), id);
            http
        })
    }
    /// The address answers as another installation: the connection is no longer trusted.
    pub async fn mismatch(&self) {
        let backend = self.backend.clone();
        let attest = tokio::spawn(async move { backend.attest_server().await.is_err() });
        let meta = serde_json::json!({"apiContract": 1, "serverId": "intruder"});
        self.accept().await.reply(200, meta).await;
        assert!(wait(attest).await.unwrap());
    }
    pub fn ui(&self, store: Store, instance: &str) -> Ui {
        let mut ui = Ui::new(
            self.backend.clone(),
            "/private".into(),
            Reads::default(),
            Arc::new(|| {}),
        )
        .with_documents(store, instance.into());
        ui.online(true);
        ui
    }
    pub async fn request(&self, method: &str, path: &str) -> Request {
        let request = self.accept().await;
        let header = &request.header;
        assert!(
            ['/', '?'].into_iter().any(|suffix| {
                header.starts_with(&format!("{method} /api/workspaces/owned/files{suffix}"))
            }),
            "{header}"
        );
        assert!(
            header.contains(&format!("path={path}")) && header.contains("directory=%2Fprivate"),
            "{header}"
        );
        request
    }
    /// The next whole request. The client can open a socket ahead and leave it idle, so the next
    /// ones are accepted meanwhile.
    pub async fn accept(&self) -> Request {
        let mut opened = self.opened.lock().await;
        wait(poll_fn(|cx| {
            loop {
                let mut index = 0;
                while index < opened.len() {
                    match opened[index].as_mut().poll(cx) {
                        Poll::Pending => index += 1,
                        Poll::Ready(request) => {
                            drop(opened.remove(index));
                            if let Some(request) = request {
                                return Poll::Ready(request);
                            }
                        }
                    }
                }
                let Poll::Ready(accepted) = self.listener.poll_accept(cx) else {
                    return Poll::Pending;
                };
                let next = Self::read_request(accepted.unwrap().0);
                opened.push(Box::into_pin(Box::new(next)));
            }
        }))
        .await
    }

    // Concurrent fixtures must accept the next connection even if a pooled
    // socket is idle. Read its request inside the per-connection task.
    pub async fn accept_socket(&self) -> TcpStream {
        wait(self.listener.accept()).await.unwrap().0
    }

    pub async fn read_until_closed(
        socket: TcpStream,
        hold: &codenomad_client::Sender<()>,
    ) -> Option<Request> {
        codenomad_client::runtime::until_closed(hold, Self::read_request(socket))
            .await
            .flatten()
    }

    async fn read_request(mut socket: TcpStream) -> Option<Request> {
        let mut bytes = Vec::new();
        while !bytes.ends_with(b"\r\n\r\n") {
            bytes.push(socket.read_u8().await.ok()?);
            assert!(bytes.len() <= 32768);
        }
        let header = String::from_utf8(bytes).unwrap();
        let length = header
            .lines()
            .find_map(|line| {
                let (key, value) = line.split_once(':')?;
                key.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().unwrap())
            })
            .unwrap_or(0);
        assert!(length <= 4096);
        let mut body = vec![0; length];
        socket.read_exact(&mut body).await.ok()?;
        let body = if body.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::from_slice(&body).unwrap()
        };
        Some(Request {
            socket,
            header,
            body,
        })
    }
    pub async fn quiet(&self) {
        assert!(
            tokio::time::timeout(Duration::from_millis(80), self.accept())
                .await
                .is_err(),
            "unexpected request"
        );
    }
}
impl Request {
    pub async fn disconnected(mut self) {
        let mut byte = [0];
        assert_eq!(wait(self.socket.read(&mut byte)).await.unwrap(), 0);
    }

    /// What `task` yields, or `None` as soon as the client closes the connection.
    pub async fn while_open<T>(&mut self, task: impl Future<Output = T>) -> Option<T> {
        let mut byte = [0];
        let mut closed = std::pin::pin!(self.socket.read(&mut byte));
        let mut task = std::pin::pin!(task);
        poll_fn(|cx| match closed.as_mut().poll(cx) {
            Poll::Ready(_) => Poll::Ready(None),
            Poll::Pending => task.as_mut().poll(cx).map(Some),
        })
        .await
    }

    pub async fn send(mut self, header: &str, body: &[u8]) {
        self.send_open(header, body).await;
    }

    pub async fn send_cancellable(mut self, header: &str, body: &[u8]) {
        expect_reply_or_disconnect(self.try_send_open(header, body).await);
    }

    pub async fn send_open(&mut self, header: &str, body: &[u8]) {
        self.try_send_open(header, body).await.unwrap();
    }

    async fn try_send_open(&mut self, header: &str, body: &[u8]) -> std::io::Result<()> {
        wait(self.socket.write_all(header.as_bytes())).await?;
        wait(self.socket.write_all(body)).await
    }

    pub async fn reply(self, status: u16, body: serde_json::Value) {
        self.try_reply(status, body).await.unwrap();
    }
    pub async fn try_reply(mut self, status: u16, body: serde_json::Value) -> std::io::Result<()> {
        let body = if status == 204 {
            Vec::new()
        } else {
            serde_json::to_vec(&body).unwrap()
        };
        let header = format!(
            "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        self.try_send_open(&header, &body).await
    }
    pub async fn preview(self, path: &str, base64: &str, version: Option<&str>) {
        let mut data = serde_json::json!({"workspaceId":"owned", "relativePath":path,
            "encoding":"base64", "contents":base64});
        if let Some(version) = version {
            data["version"] = version.into();
        }
        self.reply(200, data).await;
    }
}

#[test]
fn an_idle_socket_does_not_hold_the_next_request() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let address = http.listener.local_addr().unwrap();
        let _idle = TcpStream::connect(address).await.unwrap();
        let mut client = TcpStream::connect(address).await.unwrap();
        client
            .write_all(b"GET /next HTTP/1.1\r\n\r\n")
            .await
            .unwrap();
        assert!(http.accept().await.header.starts_with("GET /next "));
        http.quiet().await;
    });
}
