use super::check::{CheckSubscriber, Checks, checks};
#[cfg(not(mobile))]
use super::install::install_launch_options_for;
use super::*;
use codenomad_client::bounded;

#[test]
fn same_feed_subscribers_share_one_check_and_transient_errors_keep_its_offer() {
    let feed = UpdateFeed::Alpha;
    let offer = fixture_offer("2.0.0-alpha.1", feed);
    let result = CheckResult::Available(offer.clone());
    let mut checks = Checks::default();
    let subscribe = |checks: &mut Checks| {
        let (tx, rx) = bounded(1);
        let started = checks.subscribe(
            feed,
            CheckSubscriber {
                result: tx,
                wake: std::sync::Arc::new(|| {}),
            },
        );
        (started.ok().flatten(), rx)
    };
    let (first, launcher) = subscribe(&mut checks);
    let (second, info) = subscribe(&mut checks);
    let (cancel, _cancelled) = first.unwrap();
    assert!(second.is_none());
    let (outcome, subscribers) = checks.finish(&cancel, result.clone());
    for subscriber in subscribers {
        subscriber.deliver(outcome.clone());
    }
    assert_eq!(launcher.try_recv().unwrap(), result);
    assert_eq!(info.try_recv().unwrap(), result);

    for transient in [CheckResult::Busy, CheckResult::Failed("offline".into())] {
        let (started, _) = subscribe(&mut checks);
        let (cancel, _cancelled) = started.unwrap();
        checks.finish(&cancel, transient);
        assert_eq!(checks.offers, [offer.clone()]);
    }
    let (job, _) = subscribe(&mut checks);
    let (cancel, _cancelled) = job.unwrap();
    assert_eq!(checks.reserve_install(&offer), Some(true));
    assert!(cancel.is_closed());
    assert_eq!(
        checks.finish(&cancel, CheckResult::UpToDate).0,
        CheckResult::Busy
    );
    assert_eq!(checks.offers, [offer.clone()]);
    checks.installing = false;
    let (job, _) = subscribe(&mut checks);
    let (cancel, _cancelled) = job.unwrap();
    checks.finish(&cancel, CheckResult::UpToDate);
    assert!(checks.offers.is_empty());
    assert_eq!(checks.reserve_install(&offer), None);
}

#[test]
fn missing_local_request_requires_direct_loopback_on_desktop() {
    for base in [
        "http://127.0.0.1:4123/",
        "http://localhost/",
        "http://[::1]/",
    ] {
        assert!(install_source_allowed(base, false, None));
        assert!(install_source_allowed(base, false, Some(true)));
    }
    for base in ["https://remote.invalid/", "https://127.0.0.1:9898/"] {
        assert_eq!(
            install_source_allowed(base, false, None),
            cfg!(mobile),
            "{base}"
        );
    }
}

#[test]
fn local_request_cannot_override_the_desktop_transport() {
    for base in [
        "https://remote.invalid/",
        "https://127.0.0.1:9898/",
        "http://remote.invalid/",
        "http://0.0.0.0:4123/",
    ] {
        assert_eq!(
            install_source_allowed(base, false, Some(true)),
            cfg!(mobile),
            "{base}"
        );
    }
}

#[test]
fn relay_cannot_confirm_desktop_install_even_from_a_local_listener() {
    let relay = "http://127.0.0.1:4123/api/backends/test/";
    for local in [None, Some(true), Some(false)] {
        assert_eq!(
            install_source_allowed(relay, true, local),
            cfg!(mobile),
            "{local:?}"
        );
    }
}

#[test]
fn installer_revalidates_the_feed_of_a_retained_offer() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    async fn check(body: &'static str, offer: UpdateFeed) -> Result<bool, String> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let backend =
            Backend::unauthenticated(&format!("http://{}/", listener.local_addr().unwrap()))
                .unwrap();
        let server = tokio::spawn(async move {
            let (mut client, _) = listener.accept().await.unwrap();
            let mut request = [0; 1024];
            let size = client.read(&mut request).await.unwrap();
            assert!(request[..size].starts_with(b"GET /api/meta "));
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            client.write_all(response.as_bytes()).await.unwrap();
        });
        let result = offer_feed_matches(offer, Some(&backend)).await;
        server.await.unwrap();
        result
    }
    super::super::block_on(async {
        let stable = r#"{"updateFeed":"stable"}"#;
        assert_eq!(check(stable, UpdateFeed::Alpha).await, Ok(false));
        assert_eq!(check(stable, UpdateFeed::Stable).await, Ok(true));
        let default = resolve_feed(None);
        assert_eq!(check("{}", default).await, Ok(true));
        assert!(check(r#"{"updateFeed":"nightly"}"#, default).await.is_err());
        let remote = r#"{"localRequest":false,"updateFeed":"stable"}"#;
        let malformed = r#"{"localRequest":"true","updateFeed":"stable"}"#;
        for body in [remote, malformed] {
            let result = check(body, UpdateFeed::Stable).await;
            if cfg!(mobile) {
                assert_eq!(result, Ok(true));
            } else {
                assert!(result.is_err());
            }
        }
    });
}

#[cfg(not(mobile))]
#[test]
fn adapter_builds_fail_closed_config_for_current_desktop_target() {
    let cfg = default_config(
        "https://github.com/NeuralNomadsAI/CodeNomad/releases/download/v1.2.1/latest-rune.json",
        "placeholder-pubkey",
    )
    .expect("desktop target supported");
    assert_eq!(cfg.current_version, current_app_version());
    assert_eq!(Some(cfg.target.as_str()), current_target());
    assert!(cfg.target.ends_with(RUNE_TARGET_SUFFIX));
    assert!(is_rune_target(&cfg.target));
    // Test binaries are unsigned and run outside an install directory.
    assert!(!in_place_ready());
}

#[test]
fn feed_resolution_and_manual_release_fallback() {
    assert_eq!(resolve_feed(Some("alpha")), UpdateFeed::Alpha);
    assert_eq!(resolve_feed(Some("preview")), UpdateFeed::Preview);
    assert_eq!(resolve_feed(Some("stable")), UpdateFeed::Stable);
    assert!(release_fallback_url().ends_with("/releases"));
}

#[test]
fn terminal_install_outcomes_release_lease_and_reservation_before_waking_ui() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    struct OfferGuard(UpdateFeed);
    impl Drop for OfferGuard {
        fn drop(&mut self) {
            checks()
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .offers
                .retain(|old| old.feed != self.0);
        }
    }

    let _serial = lock_for_test();
    let run_case = |offer: VerifiedOffer, backend: Option<Backend>| {
        let _guard = OfferGuard(offer.feed);
        {
            let mut guard = checks().lock().unwrap();
            guard.offers.retain(|old| old.feed != offer.feed);
            guard.offers.push(offer.clone());
        }
        let (wake_tx, wake_rx) = bounded(1);
        let wake: rune::Waker = std::sync::Arc::new(move || {
            let not_installing = !checks().lock().unwrap().installing;
            let lease_free = acquire_update_lease().is_ok();
            let _ = wake_tx.try_send((not_installing, lease_free));
        });
        let rx = install_and_restart_async(offer, backend, wake).expect("install reserved");
        super::super::block_on(async move {
            let progress = rx.recv().await.unwrap();
            let observed = wake_rx.recv().await.unwrap();
            assert!(rx.recv().await.is_err());
            (progress, observed)
        })
    };

    // 1. Failed path (unsigned test binary outside an install directory).
    let default_feed = resolve_feed(None);
    let (progress, (not_installing, lease_free)) =
        run_case(fixture_offer("2.0.0", default_feed), None);
    assert!(matches!(progress, InstallProgress::Failed { .. }));
    assert!(
        not_installing,
        "InstallReservation must be dropped before waking UI on Failed"
    );
    assert!(
        lease_free,
        "UpdateLease must be dropped before waking UI on Failed"
    );

    // 2. OfferChanged path (backend reports a different feed than the retained offer).
    let (progress, (not_installing, lease_free)) = super::super::block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let backend =
            Backend::unauthenticated(&format!("http://{}/", listener.local_addr().unwrap()))
                .unwrap();
        let server = tokio::spawn(async move {
            let (mut client, _) = listener.accept().await.unwrap();
            let mut request = [0; 1024];
            let _ = client.read(&mut request).await.unwrap();
            let body = r#"{"updateFeed":"stable"}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            client.write_all(response.as_bytes()).await.unwrap();
        });
        let offer = fixture_offer("2.0.0-alpha.1", UpdateFeed::Alpha);
        let _guard = OfferGuard(offer.feed);
        {
            let mut guard = checks().lock().unwrap();
            guard.offers.retain(|old| old.feed != offer.feed);
            guard.offers.push(offer.clone());
        }
        let (wake_tx, wake_rx) = bounded(1);
        let wake: rune::Waker = std::sync::Arc::new(move || {
            let not_installing = !checks().lock().unwrap().installing;
            let lease_free = acquire_update_lease().is_ok();
            let _ = wake_tx.try_send((not_installing, lease_free));
        });
        let rx = install_and_restart_async(offer, Some(backend), wake).expect("install reserved");
        let progress = rx.recv().await.unwrap();
        let observed = wake_rx.recv().await.unwrap();
        assert!(rx.recv().await.is_err());
        server.await.unwrap();
        (progress, observed)
    });
    assert_eq!(progress, InstallProgress::OfferChanged);
    assert!(
        not_installing,
        "InstallReservation must be dropped before waking UI on OfferChanged"
    );
    assert!(
        lease_free,
        "UpdateLease must be dropped before waking UI on OfferChanged"
    );

    // 3. Busy path (external UpdateLease already held).
    let held_lease = acquire_update_lease().expect("acquire external update lease");
    let (progress, (not_installing, lease_free)) =
        run_case(fixture_offer("2.0.1", default_feed), None);
    drop(held_lease);
    assert_eq!(progress, InstallProgress::Busy);
    assert!(
        not_installing,
        "InstallReservation must be dropped before waking UI on Busy"
    );
    assert!(!lease_free);
}

#[cfg(not(mobile))]
#[test]
fn install_launch_options_preserve_config_and_pinned_profile_while_clearing_handoffs() {
    use std::{ffi::OsString, path::Path};

    let cfg = Path::new("/opt/codenomad/custom/config.yaml");
    let pinned = install_launch_options_for("1.2.0", Some(cfg), Some("work"), Some("legacy"));
    assert_eq!(
        pinned.relaunch_env,
        vec![
            (OsString::from("CLI_CONFIG"), cfg.as_os_str().to_os_string()),
            (OsString::from("CODENOMAD_PROFILE"), OsString::from("work")),
        ]
    );
    assert_eq!(
        pinned.relaunch_env_remove,
        vec![
            OsString::from("RUNE_RESTORE_PROFILE"),
            OsString::from("RUNE_AUTOMATION_PROFILE"),
            OsString::from("CODENOMAD_AUTOMATION_RELAUNCH"),
        ]
    );

    let legacy = install_launch_options_for("1.2.0", Some(cfg), None, Some("dev-v2"));
    assert_eq!(
        legacy.relaunch_env,
        vec![
            (OsString::from("CLI_CONFIG"), cfg.as_os_str().to_os_string()),
            (
                OsString::from("CODENOMAD_UPDATE_CHANNEL"),
                OsString::from("dev-v2"),
            ),
        ]
    );

    let unpinned = install_launch_options_for("1.2.0", Some(cfg), None, None);
    assert_eq!(
        unpinned.relaunch_env,
        vec![(OsString::from("CLI_CONFIG"), cfg.as_os_str().to_os_string())]
    );
}

#[test]
fn graceful_shutdown_handoff_flags_and_cleanup_are_idempotent() {
    assert!(!super::has_pending_install());
    assert!(!super::take_shutdown_request());
    super::handoff::SHUTDOWN_REQUESTED.store(true, std::sync::atomic::Ordering::Release);
    assert!(super::take_shutdown_request());
    assert!(!super::take_shutdown_request());
    super::cancel_pending_install();
    super::finish_pending_install();
    assert!(!super::has_pending_install());
}
