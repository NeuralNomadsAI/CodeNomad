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
}
