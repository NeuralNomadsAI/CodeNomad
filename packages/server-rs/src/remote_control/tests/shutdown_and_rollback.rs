use tokio::sync::Notify;

use super::super::lease::OwnerLease;
use super::*;

#[tokio::test(flavor = "current_thread")]
async fn cancel_during_slow_start_waits_for_rollback_and_dropped_start_releases_lease() {
    let dir = crate::shared::test_dir("rc-slow-start-cancel");
    let lease_file = dir.join("remote-control.owner");
    let app = build_test_app(&dir, vec![], false);
    let lease = OwnerLease::with_hooks(lease_file.clone(), 4242, Arc::new(|pid| pid == 4242));
    app.remote_control.set_lease(lease.clone());

    // 1. Cancelling a slow-path `start(Some(id))` blocked on the OS lease lock must wait for
    //    `start` to roll back `startsOnLaunch` and release the lease instead of returning
    //    `startsOnLaunch: true` prematurely.
    let req_id = Uuid::new_v4();
    let held_lease = lease.lock_mutex_file_for_test().unwrap();
    let start_task = {
        let app = app.clone();
        tokio::spawn(async move { app.remote_control.start(&app, Some(req_id)).await })
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if app.remote_control.lease_io.try_lock().is_err() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    let cancel_task = {
        let app = app.clone();
        tokio::spawn(async move { app.remote_control.stop_requested(&app, Some(req_id)).await })
    };
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert!(!cancel_task.is_finished(), "cancel must wait for pending slow-path start rollback");
    drop(held_lease);

    let cancelled_status = tokio::time::timeout(Duration::from_secs(5), cancel_task).await.unwrap().unwrap().unwrap();
    assert_eq!(cancelled_status["startsOnLaunch"], false);
    assert_eq!(cancelled_status["state"], "stopped");
    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(5), start_task).await.unwrap().unwrap(),
        Err(super::super::StartError::Failed(msg)) if msg == "Remote Control was stopped"
    ));
    let contender = OwnerLease::with_hooks(lease_file.clone(), 9999, Arc::new(|pid| pid == 4242));
    assert!(contender.try_acquire(), "owner lease must not leak after cancelled slow start");
    contender.release();

    // 2. Dropping/aborting an HTTP `start()` future mid-lease-lock must keep `lease_io` held
    //    until blocking I/O completes, then roll back both the owner lease and `startsOnLaunch`.
    let req2 = Uuid::new_v4();
    let held_lease = lease.lock_mutex_file_for_test().unwrap();
    let dropped_start = {
        let app = app.clone();
        tokio::spawn(async move { app.remote_control.start(&app, Some(req2)).await })
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if app.remote_control.lease_io.try_lock().is_err() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    dropped_start.abort();
    let _ = dropped_start.await;
    assert!(
        app.remote_control.lease_io.try_lock().is_err(),
        "dropping start future must not release lease_io while blocking OS lock is active"
    );
    drop(held_lease);
    let _settled =
        tokio::time::timeout(Duration::from_secs(5), app.remote_control.lifecycle_gate.lock()).await.unwrap();
    assert!(!app.devices.as_ref().unwrap().lock().unwrap().starts_on_launch());
    assert!(contender.try_acquire(), "owner lease must be released when dropped start rolls back");
    contender.release();

    app.remote_control.shutdown(&app).await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn regression_remote_cancel_before_lease_reports_failed_rollback() {
    cancel_at_lease(false, ShutdownOrder::NoShutdown, true).await;
}

#[tokio::test]
async fn regression_remote_cancel_during_lease_reports_failed_rollback() {
    cancel_at_lease(true, ShutdownOrder::NoShutdown, true).await;
}

#[tokio::test]
async fn regression_remote_shutdown_honors_cancel_before_lease() {
    for fail_write in [false, true] {
        cancel_at_lease(false, ShutdownOrder::AfterCancel, fail_write).await;
        cancel_at_lease(false, ShutdownOrder::BeforeCancel, fail_write).await;
    }
}

#[tokio::test]
async fn regression_remote_shutdown_honors_cancel_during_lease() {
    for fail_write in [false, true] {
        cancel_at_lease(true, ShutdownOrder::AfterCancel, fail_write).await;
        cancel_at_lease(true, ShutdownOrder::BeforeCancel, fail_write).await;
    }
}

#[tokio::test]
async fn regression_remote_shutdown_honors_cancel_during_lease_release() {
    for fail_write in [false, true] {
        cancel_at_lease(true, ShutdownOrder::CancelDuringRelease, fail_write).await;
    }
}

#[tokio::test]
async fn regression_remote_shutdown_preserves_resume_without_cancel_during_lease_release() {
    cancel_at_lease(true, ShutdownOrder::NoCancel, false).await;
}

#[tokio::test]
async fn regression_remote_delegated_release_only_honors_cancel_received_before_start_finishes() {
    for cancel_early in [true, false] {
        let dir = crate::shared::test_dir("rc-delegated-release");
        let app = build_test_app(&dir, vec![], false);
        app.remote_control.set_opener(Arc::new(|_| Box::pin(async { Err("unexpected open".into()) })));
        let mut lease = OwnerLease::new(&dir);
        let entered = Arc::new(Notify::new());
        let resume = CancellationToken::new();
        lease.release_gate = Some((entered.clone(), resume.clone()));
        app.remote_control.set_lease(lease.clone());
        let file_lock = lease.lock_mutex_file_for_test().unwrap();
        let id = Uuid::new_v4();
        let start = tokio::spawn({
            let app = app.clone();
            async move { app.remote_control.start(&app, Some(id)).await }
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            while app.remote_control.lease_io.try_lock().is_ok() {
                tokio::task::yield_now().await;
            }
            // Hold shutdown behind a prior close until Start has handed off the lease and returned.
            let (prior, rx) = tokio::sync::watch::channel(false);
            app.remote_control.state.lock().unwrap().register_closing(rx);
            let mut drain = std::pin::pin!(app.remote_control.shutdown(&app));
            assert!(futures_util::poll!(&mut drain).is_pending());
            let mut cancel = std::pin::pin!(app.remote_control.stop_requested(&app, Some(id)));
            if cancel_early {
                assert!(futures_util::poll!(&mut cancel).is_pending());
            }
            drop(file_lock);
            assert!(start.await.unwrap().is_err());
            assert!(lease.is_owner());
            prior.send(true).unwrap();
            entered.notified().await;
            let status = cancel.await.unwrap();
            assert_eq!(status["startsOnLaunch"], !cancel_early);
            resume.cancel();
            assert!(drain.await);
        })
        .await
        .unwrap();
        assert!(!lease.is_owner());
        let saved = auth::devices::open_for_test(&dir, String::new(), vec![]);
        assert_eq!(saved.lock().unwrap().starts_on_launch(), !cancel_early);
        app.remote_control.attach_router(Router::new());
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[derive(PartialEq)]
enum ShutdownOrder {
    NoShutdown,
    BeforeCancel,
    AfterCancel,
    CancelDuringRelease,
    NoCancel,
}

async fn cancel_at_lease(acquiring: bool, shutdown: ShutdownOrder, fail_write: bool) {
    let dir = crate::shared::test_dir("rc-cancel-rollback");
    let app = build_test_app(&dir, vec![], false);
    app.remote_control.set_opener(Arc::new(|_| Box::pin(async { Err("unexpected open".into()) })));
    let mut lease = OwnerLease::new(&dir);
    if matches!(shutdown, ShutdownOrder::CancelDuringRelease | ShutdownOrder::NoCancel) {
        lease.release_gate = Some((Arc::new(Notify::new()), CancellationToken::new()));
        app.remote_control.set_lease(lease.clone());
    }
    let mut file_lock = acquiring.then(|| lease.lock_mutex_file_for_test().unwrap());
    let io_gate = (!acquiring).then(|| app.remote_control.lease_io.try_lock().unwrap());
    let id = Uuid::new_v4();
    let start = tokio::spawn({
        let app = app.clone();
        async move { app.remote_control.start(&app, Some(id)).await }
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        while app.remote_control.status(&app, true)["startsOnLaunch"] != true
            || (acquiring && app.remote_control.lease_io.try_lock().is_ok())
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();

    // Fail only the rollback's registry lock; leave the saved launch choice readable.
    let lock = dir.join("remote-control-devices.json.lock");
    if fail_write {
        std::fs::remove_file(&lock).unwrap();
        std::fs::create_dir(&lock).unwrap();
    }
    let mut headers = HeaderMap::new();
    headers.insert(super::super::START_REQUEST_HEADER, id.to_string().parse().unwrap());
    let mut cancel = std::pin::pin!(super::super::cancel_route(State(app.clone()), headers));
    let mut drain = std::pin::pin!(app.remote_control.shutdown(&app));
    if shutdown == ShutdownOrder::BeforeCancel || lease.release_gate.is_some() {
        assert!(futures_util::poll!(&mut drain).is_pending());
    }
    if let Some((entered, resume)) = &lease.release_gate {
        tokio::time::timeout(Duration::from_secs(5), async {
            // Let shutdown drain ingress first so Start owns the acquired lease's release.
            while app.remote_control.state.lock().unwrap().closing.is_some() {
                tokio::task::yield_now().await;
            }
            drop(file_lock.take());
            entered.notified().await;
        })
        .await
        .unwrap();
        assert!(lease.is_owner());
        if shutdown == ShutdownOrder::NoCancel {
            resume.cancel();
            assert!(tokio::time::timeout(Duration::from_secs(5), drain).await.unwrap());
            assert!(start.await.unwrap().is_err());
            assert!(!lease.is_owner());
            assert!(auth::devices::open_for_test(&dir, String::new(), vec![]).lock().unwrap().starts_on_launch());
            app.remote_control.attach_router(Router::new());
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
    }
    assert!(futures_util::poll!(&mut cancel).is_pending());
    if let Some((_, resume)) = &lease.release_gate {
        resume.cancel();
    }
    if shutdown == ShutdownOrder::AfterCancel {
        assert!(futures_util::poll!(&mut drain).is_pending());
    }
    drop(io_gate);
    drop(file_lock);
    let response = tokio::time::timeout(Duration::from_secs(5), async {
        if shutdown != ShutdownOrder::NoShutdown {
            let (response, complete) = tokio::join!(cancel, drain);
            assert_eq!(complete, !fail_write);
            response
        } else {
            cancel.await
        }
    })
    .await
    .unwrap();
    let (code, body) = response_json(response).await;
    assert!(start.await.unwrap().is_err());
    let status = app.remote_control.status(&app, true);
    assert_eq!(status["enabled"], false);
    assert_eq!(status["startsOnLaunch"], fail_write);
    assert!(!lease.is_owner());
    let saved = || auth::devices::open_for_test(&dir, String::new(), vec![]).lock().unwrap().starts_on_launch();
    if !fail_write {
        assert_eq!(code, Status::OK);
        assert_eq!(body["startsOnLaunch"], false);
        assert!(!saved());
        app.remote_control.attach_router(Router::new());
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }
    std::fs::remove_dir(&lock).unwrap();
    assert!(saved());
    let unrelated = app.remote_control.stop_requested(&app, Some(Uuid::new_v4())).await.unwrap();
    assert_eq!(unrelated, status);
    assert!(saved());
    let retry = app.remote_control.stop_requested(&app, acquiring.then_some(id)).await.unwrap();
    assert_eq!(retry["state"], "stopped");
    assert!(retry.get("error").is_none());
    assert_eq!(retry["startsOnLaunch"], false);
    assert!(!saved());
    app.remote_control.attach_router(Router::new());
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(code, Status::SERVICE_UNAVAILABLE, "cancel: {body}; persisted startsOnLaunch=true; retry cleared it");
    assert_eq!(status["state"], "error", "Stop must remain available for retry");
    assert!(status["error"].is_string());
}

#[tokio::test]
async fn regression_remote_shutdown_distinguishes_incomplete_drain() {
    let dir = crate::shared::test_dir("rc-incomplete-drain");
    let app = build_test_app(&dir, vec![], false);
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    app.remote_control.set_opener(Arc::new({
        let entered = entered.clone();
        let release = release.clone();
        move |req| {
            let entered = entered.clone();
            let release = release.clone();
            Box::pin(async move {
                entered.notify_one();
                req.cancel.cancelled().await;
                release.notified().await;
                Err("cancelled".into())
            })
        }
    }));
    let start = tokio::spawn({
        let app = app.clone();
        async move { app.remote_control.start_at_launch(&app).await }
    });
    tokio::time::timeout(Duration::from_secs(5), entered.notified()).await.unwrap();
    let drain = || app.remote_control.shutdown(&app);
    let lease = OwnerLease::new(&dir);
    tokio::time::pause();
    let before = tokio::time::Instant::now();
    let incomplete = tokio::time::timeout(Duration::from_secs(20), drain()).await.unwrap();
    let elapsed = before.elapsed();
    tokio::time::resume();
    assert!(elapsed >= Duration::from_secs(15));
    assert!(lease.is_owner());
    assert!(app.remote_control.ingress_port().is_some());

    release.notify_one();
    assert!(start.await.unwrap().is_err());
    let complete = tokio::time::timeout(Duration::from_secs(5), drain()).await.unwrap();
    assert!(!lease.is_owner());
    assert!(app.remote_control.ingress_port().is_none());
    app.remote_control.attach_router(Router::new());
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!incomplete, "shutdown after {elapsed:?} with lease and ingress still held");
    assert!(complete);
}

#[tokio::test]
async fn regression_remote_shutdown_requires_confirmation_from_prior_close() {
    let dir = crate::shared::test_dir("rc-lost-close");
    let app = build_test_app(&dir, vec![], false);
    let (tx, rx) = tokio::sync::watch::channel(false);
    app.remote_control.state.lock().unwrap().register_closing(rx);
    drop(tx);
    assert!(!app.remote_control.shutdown(&app).await);
    app.remote_control.attach_router(Router::new());
    let _ = std::fs::remove_dir_all(&dir);
}
