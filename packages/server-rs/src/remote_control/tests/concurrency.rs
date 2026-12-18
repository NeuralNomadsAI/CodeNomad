use std::sync::atomic::AtomicUsize;

use tokio::sync::Notify;

use super::super::{
    lease::OwnerLease,
    tunnel::{OpenRequest, TunnelOpener},
};
use super::*;

#[tokio::test]
async fn stop_cancels_in_flight_start_and_allows_clean_restart() {
    let dir = crate::shared::test_dir("rc-cancel-start");
    let app = build_test_app(&dir, vec![], false);

    let entered = Arc::new(Notify::new());
    let release_slow = Arc::new(Notify::new());
    let calls = Arc::new(AtomicUsize::new(0));
    let late_closed = Arc::new(AtomicBool::new(false));

    let entered_c = entered.clone();
    let release_c = release_slow.clone();
    let calls_c = calls.clone();
    let late_closed_c = late_closed.clone();

    let opener: TunnelOpener = Arc::new(move |req: OpenRequest| {
        let entered = entered_c.clone();
        let release = release_c.clone();
        let calls = calls_c.clone();
        let late_closed = late_closed_c.clone();
        let call_num = calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            if call_num == 0 {
                // Deliberately ignore req.cancel to verify generation fencing still closes a late tunnel.
                entered.notify_one();
                release.notified().await;
                let (tunnel, closed_flag) = FakeTunnel::live(&req.route);
                return Ok(Arc::new(ClosingSpy { inner: tunnel, flag: late_closed_c_wrap(closed_flag, late_closed) })
                    as Arc<dyn TunnelSession>);
            }
            let (tunnel, _closed) = FakeTunnel::live(&req.route);
            (req.on_origin)(tunnel.url.clone());
            Ok(tunnel as Arc<dyn TunnelSession>)
        })
    });
    app.remote_control.set_opener(opener);

    let app_start = app.clone();
    let first_start = tokio::spawn(async move { start_route(State(app_start)).await });
    entered.notified().await;

    // While first start is in-flight, status reports connecting.
    let mid = auth::devices::status(State(app.clone()), None).await.0;
    assert_eq!(mid["state"], "connecting");
    assert_eq!(mid["enabled"], true);

    // Stop while first start is still blocked, then release the slow opener.
    let app_stop = app.clone();
    let stop_task = tokio::spawn(async move { stop_route(State(app_stop)).await });
    tokio::time::sleep(Duration::from_millis(20)).await;
    release_slow.notify_one();

    let (stop_code, stopped) = response_json(stop_task.await.unwrap()).await;
    assert_eq!(stop_code, Status::OK);
    assert_eq!(stopped["state"], "stopped");
    assert_eq!(stopped["enabled"], false);

    let (start1_code, start1_body) = response_json(first_start.await.unwrap()).await;
    assert_eq!(start1_code, Status::BAD_GATEWAY);
    assert_eq!(start1_body["error"], "Remote Control was stopped");
    assert!(late_closed.load(Ordering::SeqCst), "abandoned late tunnel must be closed");
    assert!(app.remote_control.ingress_port().is_none());

    // Subsequent start cleanly opens a fresh ingress and tunnel.
    let (start2_code, start2_body) = response_json(start_route(State(app.clone())).await).await;
    assert_eq!(start2_code, Status::OK);
    assert_eq!(start2_body["status"]["state"], "connected");
    assert!(app.remote_control.ingress_port().is_some());

    app.remote_control.shutdown(&app).await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn explicit_start_remains_visible_and_cancellable_with_another_lease_owner() {
    let dir = crate::shared::test_dir("rc-contended-start");
    let file = dir.join("remote-control.owner");
    let owner = OwnerLease::with_hooks(file.clone(), 1001, Arc::new(|_| true));
    assert!(owner.try_acquire());

    let app = build_test_app(&dir, vec![], false);
    app.remote_control.set_lease(OwnerLease::with_hooks(file.clone(), 2002, Arc::new(|_| true)));
    let entered = Arc::new(Notify::new());
    let opening = entered.clone();
    let ready = Arc::new(Notify::new());
    let bridge_ready = ready.clone();
    app.remote_control.set_opener(Arc::new(move |req| {
        let opening = opening.clone();
        let bridge_ready = bridge_ready.clone();
        Box::pin(async move {
            opening.notify_one();
            tokio::select! {
                _ = req.cancel.cancelled() => Err("Remote Control was stopped".into()),
                _ = bridge_ready.notified() => Ok(FakeTunnel::live(&req.route).0 as Arc<dyn TunnelSession>),
            }
        })
    }));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let router = auth::routes().merge(auth::local_routes()).with_state(app.clone());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(3)).build().unwrap();
    let make_start = |id: Uuid| {
        client
            .post(format!("{base}/api/remote-control/start"))
            .header(super::super::START_REQUEST_HEADER, id.to_string())
    };
    let make_cancel = |id: Uuid| {
        client
            .post(format!("{base}/api/remote-control/stop"))
            .header(super::super::START_REQUEST_HEADER, id.to_string())
    };
    let pending = Uuid::new_v4();
    assert_eq!(make_cancel(pending).send().await.unwrap().status(), Status::OK);
    assert_eq!(make_start(pending).send().await.unwrap().status(), Status::BAD_GATEWAY);
    assert!(app.remote_control.ingress_port().is_none());

    let active = Uuid::new_v4();
    let start = tokio::spawn(make_start(active).send());
    tokio::time::timeout(Duration::from_secs(2), entered.notified()).await.unwrap();
    assert!(!start.is_finished());

    let status: Value =
        client.get(format!("{base}/api/remote-control/status")).send().await.unwrap().json().await.unwrap();
    assert_eq!(status["state"], "connecting");
    assert_eq!(status["enabled"], true);

    let late = Uuid::new_v4();
    let still_running: Value = make_cancel(late).send().await.unwrap().json().await.unwrap();
    assert_eq!(still_running["state"], "connecting");
    assert_eq!(make_start(late).send().await.unwrap().status(), Status::BAD_GATEWAY);
    assert!(!start.is_finished());

    let stopped: Value = make_cancel(active).send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    assert_eq!(stopped["state"], "stopped");
    assert_eq!(stopped["startsOnLaunch"], false);
    let cancelled = start.await.unwrap().unwrap();
    assert_eq!(cancelled.status(), Status::BAD_GATEWAY);
    assert_eq!(cancelled.json::<Value>().await.unwrap()["error"], "Remote Control was stopped");
    assert!(app.remote_control.ingress_port().is_none());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "1001");

    let active = Uuid::new_v4();
    let start = tokio::spawn(make_start(active).send());
    tokio::time::timeout(Duration::from_secs(2), entered.notified()).await.unwrap();
    let joined = Uuid::new_v4();
    let mut joined_start = std::pin::pin!(app.remote_control.start(&app, Some(joined)));
    assert!(futures_util::poll!(&mut joined_start).is_pending());
    assert_eq!(make_cancel(joined).send().await.unwrap().status(), Status::OK);
    ready.notify_one();
    let started: Value = start.await.unwrap().unwrap().error_for_status().unwrap().json().await.unwrap();
    assert_eq!(started["status"]["state"], "connected");
    assert!(matches!(joined_start.await, Err(super::super::StartError::Failed(_))));
    let pairing = started["pairing"]["id"].as_str().unwrap();
    assert_eq!(app.remote_control.status(&app, true)["tunnelPairingId"], pairing);
    assert!(app.remote_control.status(&app, false).get("tunnelPairingId").is_none());
    let response = client.post(format!("{base}/api/remote-control/stop")).send().await.unwrap();
    assert_eq!(response.status(), Status::OK);
    assert!(app.remote_control.status(&app, true).get("tunnelPairingId").is_none());

    server.abort();
    owner.release();
    let _ = std::fs::remove_dir_all(&dir);
}

fn late_closed_c_wrap(inner: Arc<AtomicBool>, outer: Arc<AtomicBool>) -> (Arc<AtomicBool>, Arc<AtomicBool>) {
    (inner, outer)
}

struct ClosingSpy {
    inner: Arc<FakeTunnel>,
    flag: (Arc<AtomicBool>, Arc<AtomicBool>),
}

impl TunnelSession for ClosingSpy {
    fn hostname(&self) -> &str {
        self.inner.hostname()
    }
    fn url(&self) -> &str {
        self.inner.url()
    }
    fn state(&self) -> TunnelState {
        self.inner.state()
    }
    fn take_closed(&self) -> Option<oneshot::Receiver<Option<String>>> {
        self.inner.take_closed()
    }
    fn close(&self) -> Pin<Box<dyn std::future::Future<Output = bool> + Send + '_>> {
        self.flag.0.store(true, Ordering::SeqCst);
        self.flag.1.store(true, Ordering::SeqCst);
        self.inner.close()
    }
}

#[tokio::test]
async fn overlapping_start_waits_for_active_tunnel_close_and_lease_release_follows_close() {
    let dir = crate::shared::test_dir("rc-overlap-close");
    let app = build_test_app(&dir, vec![], false);

    let close_entered = Arc::new(Notify::new());
    let release_close = Arc::new(Notify::new());
    let close_finished = Arc::new(AtomicBool::new(false));
    let second_started_after_close = Arc::new(AtomicBool::new(false));
    let calls = Arc::new(AtomicUsize::new(0));

    let ce = close_entered.clone();
    let rc = release_close.clone();
    let cf = close_finished.clone();
    let ss = second_started_after_close.clone();
    let calls_c = calls.clone();

    struct SlowCloseTunnel {
        inner: Arc<FakeTunnel>,
        entered: Arc<Notify>,
        release: Arc<Notify>,
        finished: Arc<AtomicBool>,
    }
    impl TunnelSession for SlowCloseTunnel {
        fn hostname(&self) -> &str {
            self.inner.hostname()
        }
        fn url(&self) -> &str {
            self.inner.url()
        }
        fn state(&self) -> TunnelState {
            self.inner.state()
        }
        fn take_closed(&self) -> Option<oneshot::Receiver<Option<String>>> {
            self.inner.take_closed()
        }
        fn close(&self) -> Pin<Box<dyn std::future::Future<Output = bool> + Send + '_>> {
            let entered = self.entered.clone();
            let release = self.release.clone();
            let finished = self.finished.clone();
            Box::pin(async move {
                entered.notify_one();
                release.notified().await;
                finished.store(true, Ordering::SeqCst);
                true
            })
        }
    }

    app.remote_control.set_opener(Arc::new(move |req: OpenRequest| {
        let ce = ce.clone();
        let rc = rc.clone();
        let cf = cf.clone();
        let ss = ss.clone();
        let n = calls_c.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            if n == 0 {
                let (inner, _) = FakeTunnel::live(&req.route);
                (req.on_origin)(inner.url.clone());
                return Ok(Arc::new(SlowCloseTunnel { inner, entered: ce, release: rc, finished: cf })
                    as Arc<dyn TunnelSession>);
            }
            ss.store(cf.load(Ordering::SeqCst), Ordering::SeqCst);
            let (inner, _) = FakeTunnel::live(&req.route);
            (req.on_origin)(inner.url.clone());
            Ok(inner as Arc<dyn TunnelSession>)
        })
    }));

    let (code, _) = response_json(start_route(State(app.clone())).await).await;
    assert_eq!(code, Status::OK);

    // Begin stop; it blocks inside SlowCloseTunnel::close().
    let app_stop = app.clone();
    let stop_task = tokio::spawn(async move { stop_route(State(app_stop)).await });
    close_entered.notified().await;

    // Lease must STILL be held while bridge close has not finished!
    assert!(dir.join("remote-control.owner").exists(), "lease must remain held until tunnel close finishes");

    // Start a second tunnel concurrently while stop is still awaiting close().
    let app_start2 = app.clone();
    let start2_task = tokio::spawn(async move { start_route(State(app_start2)).await });
    tokio::time::sleep(Duration::from_millis(25)).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1, "new start must wait for active tunnel close");

    release_close.notify_one();
    assert_eq!(stop_task.await.unwrap().status(), Status::OK);
    let (code2, body2) = response_json(start2_task.await.unwrap()).await;
    assert_eq!(code2, Status::OK);
    assert_eq!(body2["status"]["state"], "connected");
    assert!(second_started_after_close.load(Ordering::SeqCst), "second opener ran strictly after first close finished");

    app.remote_control.shutdown(&app).await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn start_timeout_during_slow_stop_still_releases_lease_when_stop_finishes() {
    struct GatedCloseTunnel {
        hostname: String,
        url: String,
        close_started: Arc<Notify>,
        allow_close: Arc<Notify>,
    }
    impl TunnelSession for GatedCloseTunnel {
        fn hostname(&self) -> &str {
            &self.hostname
        }
        fn url(&self) -> &str {
            &self.url
        }
        fn state(&self) -> TunnelState {
            TunnelState::Connected
        }
        fn take_closed(&self) -> Option<oneshot::Receiver<Option<String>>> {
            None
        }
        fn close(&self) -> Pin<Box<dyn std::future::Future<Output = bool> + Send + '_>> {
            let started = self.close_started.clone();
            let allow = self.allow_close.clone();
            Box::pin(async move {
                started.notify_waiters();
                allow.notified().await;
                true
            })
        }
    }

    let dir = crate::shared::test_dir("rc-start-timeout-lease");
    let app = build_test_app(&dir, vec![], false);
    let close_started = Arc::new(Notify::new());
    let allow_close = Arc::new(Notify::new());
    let cs = close_started.clone();
    let ac = allow_close.clone();
    app.remote_control.set_opener(Arc::new(move |req: OpenRequest| {
        let cs = cs.clone();
        let ac = ac.clone();
        Box::pin(async move {
            let hostname = format!("{}.tunnel.example", req.route);
            let url = format!("https://{hostname}");
            (req.on_origin)(url.clone());
            Ok(Arc::new(GatedCloseTunnel { hostname, url, close_started: cs, allow_close: ac })
                as Arc<dyn TunnelSession>)
        })
    }));
    app.remote_control.set_prior_wait(Duration::from_millis(60));

    // Start acquires the launch lease.
    let _ = app.remote_control.start(&app, None).await.unwrap();
    let contender = OwnerLease::with_hooks(
        dir.join("remote-control.owner"),
        std::process::id().wrapping_add(1),
        Arc::new(|pid| pid == std::process::id()),
    );
    assert!(!contender.try_acquire(), "lease must be held while tunnel is active");

    // Begin Stop (which blocks inside GatedCloseTunnel::close).
    let started_wait = close_started.notified();
    let app_stop = app.clone();
    let stop_task = tokio::spawn(async move { app_stop.remote_control.stop(&app_stop).await });
    tokio::time::timeout(Duration::from_secs(2), started_wait).await.unwrap();

    // Start during slow Stop times out waiting on `prev_closing`, advancing generation.
    let err = app.remote_control.start(&app, None).await.unwrap_err();
    match err {
        super::super::StartError::Failed(msg) => assert!(msg.contains("still closing"), "unexpected error: {msg}"),
        super::super::StartError::Disabled => panic!("expected Failed, got Disabled"),
    }
    assert!(!contender.try_acquire(), "lease must remain held while old bridge is still closing");

    // Once the old bridge finishes closing, the lease MUST be released even though Start advanced generation.
    allow_close.notify_waiters();
    assert!(stop_task.await.unwrap().is_ok());
    assert!(contender.try_acquire(), "lease must be released once old bridge finishes closing");
    contender.release();

    app.remote_control.shutdown(&app).await;
    let _ = std::fs::remove_dir_all(&dir);
}
