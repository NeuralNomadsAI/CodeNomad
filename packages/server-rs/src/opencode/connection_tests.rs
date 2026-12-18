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

impl Native {
    pub(crate) fn test_connection(address: SocketAddr) -> Self {
        let url = Url::parse(&format!("http://{address}")).unwrap();
        let client = Client::builder().no_proxy().build().unwrap();
        let probe_client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .pool_max_idle_per_host(0)
            .build()
            .unwrap();
        let inner = Arc::new(NativeInner {
            client: client.clone(),
            probe_client,
            endpoint: RwLock::new(Some(Arc::new(Endpoint {
                url,
                password: "synthetic".into(),
                version: String::new(),
                pid: 0,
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
        *self.inner.endpoint.write().unwrap() =
            Some(Arc::new(Endpoint { url, password: "synthetic".into(), version: String::new(), pid: 0 }));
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
}
