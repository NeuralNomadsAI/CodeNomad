//! Test helpers for `Native` connections and binary-adoption unit tests.
use std::{
    net::SocketAddr,
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use reqwest::{Client, Url};
use tokio::time::Instant;

use super::{
    RECHECK, admission,
    connection::{Native, NativeInner},
    daemon::Endpoint,
};

/// Keep the port reserved without listening so another fixture cannot accept the request.
pub(super) fn non_listening_socket() -> tokio::net::TcpSocket {
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    socket
}

impl Native {
    pub(crate) fn test_connection(address: SocketAddr) -> Self {
        Self::test_connection_with_identity(address, 0, "")
    }

    pub(crate) fn test_connection_with_identity(address: SocketAddr, pid: u64, version: &str) -> Self {
        let url = Url::parse(&format!("http://{address}")).unwrap();
        let client = Client::builder().no_proxy().build().unwrap();
        let keepalive_client = Client::builder().no_proxy().build().unwrap();
        let probe_client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .pool_max_idle_per_host(0)
            .build()
            .unwrap();
        let inner = Arc::new(NativeInner {
            client: client.clone(),
            keepalive_client,
            use_long_keepalive: AtomicBool::new(false),
            probe_client,
            endpoint: RwLock::new(Some(Arc::new(Endpoint {
                url,
                password: "synthetic".into(),
                version: version.into(),
                pid,
            }))),
            capabilities: RwLock::new(admission::Capabilities::default()),
            lifecycle: RwLock::new(None),
            config_path: RwLock::new(None),
            pinned_binary: AtomicBool::new(false),
            binary_adopt: tokio::sync::Mutex::new(()),
            generation: AtomicU64::new(0),
            next_flight_id: AtomicU64::new(0),
            validated: Mutex::new(Some(Instant::now())),
            recheck_forced: AtomicBool::new(false),
            inflight: Mutex::new(None),
            health_probing: Mutex::new(None),
            retired: tokio::sync::Notify::new(),
        });
        Self { client, inner }
    }

    pub(crate) fn replace_test_endpoint(&self, address: SocketAddr) {
        let url = Url::parse(&format!("http://{address}")).unwrap();
        let mut slot = self.inner.endpoint.write().unwrap();
        self.inner.set_endpoint(
            &mut slot,
            Some(Arc::new(Endpoint { url, password: "synthetic".into(), version: String::new(), pid: 0 })),
        );
        drop(slot);
        let mut validated = self.inner.validated.lock().unwrap();
        self.inner.record_validated(&mut validated);
        drop(validated);
        self.inner.retired.notify_waiters();
    }

    pub(crate) fn set_test_capabilities(&self, capabilities: admission::Capabilities) {
        *self.inner.capabilities.write().unwrap() = capabilities;
    }

    pub(crate) fn invalidate_test_endpoint(&self, endpoint: &Arc<Endpoint>) {
        let live = self.inner.endpoint.read().unwrap();
        if live.as_ref().is_some_and(|e| Arc::ptr_eq(e, endpoint)) {
            *self.inner.validated.lock().unwrap() = None;
            drop(live);
            self.inner.retired.notify_waiters();
        }
    }

    pub(crate) fn expire_validation_for_test(&self) {
        let mut validated = self.inner.validated.lock().unwrap();
        if let Some(at) = validated.as_mut() {
            if let Some(earlier) = Instant::now().checked_sub(RECHECK + Duration::from_secs(1)) {
                *at = earlier;
            }
            self.inner.recheck_forced.store(true, Ordering::SeqCst);
        }
    }

    pub(crate) fn has_inflight_acquire_for_test(&self) -> bool {
        self.inner.inflight.lock().unwrap().is_some()
    }

    pub(crate) fn has_health_probe_for_test(&self) -> bool {
        self.inner.health_probing.lock().unwrap_or_else(|e| e.into_inner()).is_some()
    }
}

mod adopt_tests {
    use super::*;

    fn test_endpoint() -> Arc<Endpoint> {
        Arc::new(Endpoint {
            url: Url::parse("http://127.0.0.1:4096").unwrap(),
            password: "pw".into(),
            version: "2.5.0".into(),
            pid: 1234,
        })
    }

    #[tokio::test]
    async fn adopt_binary_wakes_wait_retired_immediately() {
        let native = Arc::new(Native::connect("fake-a").unwrap());
        let endpoint = test_endpoint();
        *native.inner.endpoint.write().unwrap() = Some(endpoint.clone());
        *native.inner.validated.lock().unwrap() = Some(Instant::now());
        assert!(native.current(&endpoint));

        let waiter = {
            let native = native.clone();
            let endpoint = endpoint.clone();
            tokio::spawn(async move {
                native.wait_retired(&endpoint).await;
            })
        };
        tokio::task::yield_now().await;
        assert!(!waiter.is_finished(), "wait_retired must stay pending before adopt_binary");

        // Same binary is a no-op and must not retire or wake the current connection.
        native.adopt_binary("fake-a");
        tokio::task::yield_now().await;
        assert!(!waiter.is_finished(), "same-binary adopt_binary must stay a no-op");
        assert!(native.current(&endpoint));

        // Adopting a new binary invalidates the endpoint and wakes `wait_retired` immediately.
        native.adopt_binary("fake-b");
        tokio::time::timeout(Duration::from_secs(2), waiter)
            .await
            .expect("adopt_binary must wake wait_retired immediately")
            .unwrap();
        assert!(!native.current(&endpoint));
        assert_eq!(native.inner.lifecycle.read().unwrap().as_ref().map(|l| l.binary.as_str()), Some("fake-b"));
    }

    #[test]
    fn pool_idle_timeout_scales_only_for_opencode_2_6_4_and_newer() {
        use crate::opencode::{POOL_IDLE_TIMEOUT, POOL_IDLE_TIMEOUT_KEEPALIVE_60S, pool_idle_timeout_for};

        assert_eq!(POOL_IDLE_TIMEOUT, Duration::from_secs(2));
        assert_eq!(POOL_IDLE_TIMEOUT_KEEPALIVE_60S, Duration::from_secs(30));

        for legacy in ["", "unknown", "0.0.0-beta-123", "2.4.2", "2.6.3", "2.6.4-rc.1"] {
            assert_eq!(
                pool_idle_timeout_for(legacy),
                POOL_IDLE_TIMEOUT,
                "version {legacy:?} must use the 2 s legacy pool idle timeout"
            );
        }
        for modern in ["2.6.4", "v2.6.4", "2.6.4+build.1", "2.6.5", "2.7.0", "2.7.0-beta.1", "3.0.0"] {
            assert_eq!(
                pool_idle_timeout_for(modern),
                POOL_IDLE_TIMEOUT_KEEPALIVE_60S,
                "version {modern:?} must use the 30 s keep-alive pool idle timeout"
            );
        }
    }

    #[test]
    fn native_selects_keepalive_client_by_endpoint_version() {
        let native = Native::connect("fake-cli").unwrap();
        let make_endpoint = |version: &str| Endpoint {
            url: Url::parse("http://127.0.0.1:4096").unwrap(),
            password: "pw".into(),
            version: version.into(),
            pid: 1234,
        };

        // Before discovery, active client defaults to the 2 s legacy pool.
        assert!(std::ptr::eq(native.http_client(), &native.inner.client));

        let legacy = make_endpoint("2.6.3");
        let modern = make_endpoint("2.6.4");
        let future = make_endpoint("2.7.0");
        let unknown = make_endpoint("");

        assert!(std::ptr::eq(native.client_for(&legacy), &native.inner.client));
        assert!(std::ptr::eq(native.client_for(&unknown), &native.inner.client));
        assert!(std::ptr::eq(native.client_for(&modern), &native.inner.keepalive_client));
        assert!(std::ptr::eq(native.client_for(&future), &native.inner.keepalive_client));

        // Attaching a 2.6.4 endpoint switches the active `http_client()` to the 30 s keep-alive pool.
        let generation = native.inner.generation.load(Ordering::SeqCst);
        let attached = native.attach_discovered(generation, modern, admission::Capabilities::default()).unwrap();
        assert!(std::ptr::eq(native.http_client(), &native.inner.keepalive_client));
        assert!(std::ptr::eq(native.client_for(&attached), &native.inner.keepalive_client));

        // Clearing or switching back to a < 2.6.4 endpoint restores the 2 s legacy pool.
        {
            let mut slot = native.inner.endpoint.write().unwrap();
            native.inner.set_endpoint(&mut slot, Some(Arc::new(legacy)));
        }
        assert!(std::ptr::eq(native.http_client(), &native.inner.client));

        {
            let mut slot = native.inner.endpoint.write().unwrap();
            native.inner.set_endpoint(&mut slot, Some(Arc::new(future)));
        }
        assert!(std::ptr::eq(native.http_client(), &native.inner.keepalive_client));

        {
            let mut slot = native.inner.endpoint.write().unwrap();
            native.inner.set_endpoint(&mut slot, None);
        }
        assert!(std::ptr::eq(native.http_client(), &native.inner.client));
    }

    #[tokio::test]
    async fn send_idempotent_with_retry_retries_get_and_head_once_and_never_retries_post() {
        use std::sync::atomic::AtomicUsize;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let connections = Arc::new(AtomicUsize::new(0));
        let requests = Arc::new(AtomicUsize::new(0));
        let post_hits = Arc::new(AtomicUsize::new(0));

        let server = tokio::spawn({
            let connections = Arc::clone(&connections);
            let requests = Arc::clone(&requests);
            let post_hits = Arc::clone(&post_hits);
            async move {
                while let Ok((mut socket, _)) = listener.accept().await {
                    let requests = Arc::clone(&requests);
                    let post_hits = Arc::clone(&post_hits);
                    connections.fetch_add(1, Ordering::SeqCst);
                    tokio::spawn(async move {
                        let mut reqs_on_socket = 0usize;
                        loop {
                            let mut head = Vec::new();
                            let mut byte = [0u8; 1];
                            while !head.ends_with(b"\r\n\r\n") {
                                match socket.read(&mut byte).await {
                                    Ok(1) => head.push(byte[0]),
                                    _ => return,
                                }
                            }
                            reqs_on_socket += 1;
                            requests.fetch_add(1, Ordering::SeqCst);
                            let head_lc = String::from_utf8_lossy(&head).to_ascii_lowercase();
                            if head_lc.starts_with("post ") {
                                post_hits.fetch_add(1, Ordering::SeqCst);
                            }
                            if reqs_on_socket == 1 {
                                let reply = if head_lc.starts_with("head ") {
                                    "HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: keep-alive\r\n\r\n"
                                } else {
                                    "HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: keep-alive\r\n\r\n{}"
                                };
                                if socket.write_all(reply.as_bytes()).await.is_err() || socket.flush().await.is_err() {
                                    return;
                                }
                                continue;
                            }
                            // Drop the reused keep-alive connection before sending any HTTP response.
                            drop(socket);
                            return;
                        }
                    });
                }
            }
        });

        let client = Client::builder().no_proxy().pool_idle_timeout(Duration::from_secs(30)).build().unwrap();
        let url = format!("http://{addr}/api/model");

        // Prime socket #1 with an initial GET.
        let primed = crate::opencode::send_idempotent_with_retry(client.get(&url)).await.unwrap();
        assert_eq!(primed.status(), reqwest::StatusCode::OK);
        assert_eq!(primed.text().await.unwrap(), "{}");
        assert_eq!(connections.load(Ordering::SeqCst), 1);

        // Second GET reuses socket #1, hits peer EOF, retries once on fresh socket #2, and succeeds.
        let retried_get = crate::opencode::send_idempotent_with_retry(client.get(&url)).await.unwrap();
        assert_eq!(retried_get.status(), reqwest::StatusCode::OK);
        assert_eq!(retried_get.text().await.unwrap(), "{}");
        assert_eq!(connections.load(Ordering::SeqCst), 2);
        assert_eq!(requests.load(Ordering::SeqCst), 3);

        // HEAD reuses socket #2, hits peer EOF, retries once on fresh socket #3, and succeeds.
        let retried_head = crate::opencode::send_idempotent_with_retry(client.head(&url)).await.unwrap();
        assert_eq!(retried_head.status(), reqwest::StatusCode::OK);
        let _ = retried_head.bytes().await.unwrap();
        assert_eq!(connections.load(Ordering::SeqCst), 3);
        assert_eq!(requests.load(Ordering::SeqCst), 5);

        // POST reuses socket #3, hits peer EOF, and must NEVER retry.
        let post_err = crate::opencode::send_idempotent_with_retry(client.post(&url).body("{}"))
            .await
            .expect_err("POST must never retry on closed reused socket");
        assert!(
            crate::opencode::is_stale_reused_socket_error(&post_err),
            "closed reused socket error should classify as stale socket: {post_err}"
        );
        assert_eq!(post_hits.load(Ordering::SeqCst), 1);
        assert_eq!(connections.load(Ordering::SeqCst), 3);

        server.abort();
    }

    #[tokio::test]
    async fn send_idempotent_with_retry_never_retries_timeout_or_connect_refused() {
        use std::sync::atomic::AtomicUsize;
        use tokio::io::AsyncReadExt;

        let client = Client::builder().no_proxy().build().unwrap();

        // 1. Fresh connection refused must not classify as stale socket or retry.
        let dead = non_listening_socket();
        let dead_addr = dead.local_addr().unwrap();
        let connect_err =
            crate::opencode::send_idempotent_with_retry(client.get(format!("http://{dead_addr}/api/model")))
                .await
                .expect_err("closed port must fail");
        assert!(
            !crate::opencode::is_stale_reused_socket_error(&connect_err),
            "connect refused must not classify as stale reused socket: {connect_err:?}"
        );

        // 2. Request timeout must never retry.
        let slow = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let slow_addr = slow.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let server = tokio::spawn({
            let hits = Arc::clone(&hits);
            async move {
                while let Ok((mut socket, _)) = slow.accept().await {
                    let hits = Arc::clone(&hits);
                    tokio::spawn(async move {
                        let mut buf = [0u8; 256];
                        let _ = socket.read(&mut buf).await;
                        hits.fetch_add(1, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_secs(5)).await;
                    });
                }
            }
        });
        let timeout_err = crate::opencode::send_idempotent_with_retry(
            client.get(format!("http://{slow_addr}/api/model")).timeout(Duration::from_millis(120)),
        )
        .await
        .expect_err("stalled upstream must time out");
        assert!(timeout_err.is_timeout(), "expected timeout error, got: {timeout_err}");
        assert!(
            !crate::opencode::is_stale_reused_socket_error(&timeout_err),
            "timeout must not classify as stale reused socket: {timeout_err}"
        );
        assert_eq!(hits.load(Ordering::SeqCst), 1, "timeout must not trigger a retry");

        server.abort();
    }
}
