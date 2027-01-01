use super::*;

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn direct_sidecar_access_requires_a_current_successful_probe() {
    use crate::{
        files::test_http::{Http, wait},
        launcher::Launcher,
    };
    use serde_json::json;
    platform::block_on(async {
        let http = Http::new().await;
        let meta = json!({"serverId":"direct","apiContract":1,"capabilities":["sidecars"],
                          "localRequest":false,"sidecarsAllowed":true});
        http.backend.client.require_attestation();
        let (watch, task) = codenomad_client::settings::PreferencesWatch::task(
            http.backend.clone(),
            None,
            std::sync::Arc::new(|| {}),
        );
        platform::spawn(task);
        let probe = http.accept().await;
        assert!(probe.header.starts_with("GET /api/meta "));
        probe.reply(200, meta.clone()).await;
        let mut events = http.accept().await;
        assert!(events.header.starts_with("GET /api/events"));
        events
            .send_open(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n",
                b": ok\n\n",
            )
            .await;
        wait(async {
            while !watch.is_connected() {
                tokio::task::yield_now().await;
            }
        })
        .await;
        let mut l = Launcher::fixture();
        l.server_id = Some("direct".into());
        l.connection = Some(http.backend.clone());
        l.connection_generation = 1;
        l.version_meta = VersionMeta::from_json(&meta);
        let mut s = crate::init();
        s.screen = crate::Screen::Launcher(Box::new(l));
        let allowed = crate::launcher::remote_sidecars::content_allowed;
        sync_with_attested(&mut s, VersionMeta::from_json(&meta));
        assert!(allowed(&s));
        let revision = || http.backend.client.preferences_revision(Owner::Server);
        let initial = revision();
        events
            .send_open(
                "",
                b"data: {\"type\":\"storage.configChanged\",\"owner\":\"server\",\"value\":{}}\n\n",
            )
            .await;
        wait(async {
            while revision() == initial {
                tokio::task::yield_now().await;
            }
        })
        .await;
        let before_poll = allowed(&s);
        poll(&mut s);
        let request = http.accept().await;
        let pending = allowed(&s);
        request.reply(503, json!({})).await;
        wait(async {
            while !s.version_refresh.delayed {
                poll(&mut s);
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert_eq!(
            (before_poll, pending, allowed(&s)),
            (false, false, false),
            "invalidated, pending and failed probes"
        );
        invalidate_sidecar_access(&mut s);
        poll(&mut s);
        http.accept().await.reply(200, meta).await;
        wait(async {
            while !allowed(&s) {
                poll(&mut s);
                tokio::task::yield_now().await;
            }
        })
        .await;
    });
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn multi_backend_toggle_reprobes_meta_without_clobbering_current_meta() {
    let mut s = crate::init();
    let mut launcher = crate::launcher::Launcher::fixture();
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    launcher.connection = Some(backend);
    launcher.connection_generation = 1;
    let initial = VersionMeta {
        servers_usable: Some(false),
        local_request: Some(false),
        ..Default::default()
    };
    launcher.version_meta = Some(initial.clone());
    s.screen = crate::Screen::Launcher(Box::new(launcher));
    crate::settings::fixture_config_doc(
        &mut s,
        serde_json::json!({ "settings": { "multiBackend": false } }),
    );

    assert!(sync(&mut s));
    assert!(!sync(&mut s), "unchanged multi_backend must not refetch");
    assert_eq!(
        s.screen.launcher().unwrap().version_meta.as_ref(),
        Some(&initial)
    );

    crate::settings::fixture_config_doc(
        &mut s,
        serde_json::json!({ "settings": { "multiBackend": true } }),
    );
    assert!(
        sync(&mut s),
        "enabling multi_backend must re-probe /api/meta"
    );
    assert!(s.version_refresh.flight.is_some());
    assert_eq!(
        s.screen.launcher().unwrap().version_meta.as_ref(),
        Some(&initial),
        "re-probing must not clobber existing version_meta while in flight"
    );
    assert!(!sync(&mut s));

    crate::settings::fixture_config_doc(
        &mut s,
        serde_json::json!({ "settings": { "multiBackend": false } }),
    );
    assert!(
        sync(&mut s),
        "disabling multi_backend must also re-probe /api/meta"
    );
    assert_eq!(
        s.screen.launcher().unwrap().version_meta.as_ref(),
        Some(&initial)
    );
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn attested_meta_avoids_redundant_immediate_fetch_until_multi_backend_changes() {
    let mut s = crate::init();
    let mut launcher = crate::launcher::Launcher::fixture();
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    launcher.connection = Some(backend);
    launcher.connection_generation = 1;
    let attested = VersionMeta {
        server_version: Some("2.0.0".into()),
        servers_usable: Some(true),
        local_request: Some(true),
        ..Default::default()
    };
    launcher.version_meta = Some(attested.clone());
    s.screen = crate::Screen::Launcher(Box::new(launcher));
    crate::settings::fixture_config_doc(
        &mut s,
        serde_json::json!({ "settings": { "multiBackend": false } }),
    );

    assert!(sync_with_attested(&mut s, Some(attested.clone())));
    assert!(
        s.version_refresh.flight.is_none(),
        "attested meta without update feed must skip redundant immediate /api/meta fetch"
    );
    assert!(
        !sync(&mut s),
        "subsequent poll sync must not start a redundant /api/meta fetch"
    );
    assert!(s.version_refresh.flight.is_none());

    crate::settings::fixture_config_doc(
        &mut s,
        serde_json::json!({ "settings": { "multiBackend": true } }),
    );
    assert!(
        sync(&mut s),
        "toggling multiBackend must still re-probe /api/meta"
    );
    assert!(s.version_refresh.flight.is_some());
}

#[cfg(test)]
#[test]
fn missing_initial_meta_retries_with_bounded_startup_backoff_and_resets_on_success() {
    let mut retries = 0;
    assert_eq!(next_refresh_delay_ms(None, true, &mut retries), Some(2_000));
    assert_eq!(next_refresh_delay_ms(None, true, &mut retries), Some(4_000));
    assert_eq!(next_refresh_delay_ms(None, true, &mut retries), Some(8_000));
    assert_eq!(
        next_refresh_delay_ms(None, true, &mut retries),
        Some(16_000)
    );
    assert_eq!(
        next_refresh_delay_ms(None, true, &mut retries),
        Some(REFRESH_INTERVAL_MS)
    );
    assert_eq!(retries, STARTUP_RETRY_MS.len());

    let loaded = VersionMeta::fixture_local_servers();
    assert_eq!(
        next_refresh_delay_ms(Some(&loaded), false, &mut retries),
        None
    );
    assert_eq!(retries, 0);
    assert_eq!(
        next_refresh_delay_ms(None, false, &mut retries),
        Some(REFRESH_INTERVAL_MS)
    );
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn home_meta_reprobes_stale_pre_toggle_meta_when_multi_backend_enabled_and_preserves_existing_meta()
{
    use codenomad_client::settings::servers::RemoteServerProfile;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        time::{Duration, Instant},
    };

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let body = serde_json::json!({
                "localRequest": true,
                "capabilities": ["saved-profile-open"],
                "servers": {
                    "usable": true,
                    "manageable": true,
                    "secretEntryAllowed": true
                }
            })
            .to_string();
            let _ = stream.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            );
        }
    });

    let mut s = crate::init();
    let home_backend =
        crate::backend::Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
    let remote_backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let stale = VersionMeta {
        servers_usable: Some(false),
        local_request: Some(true),
        ..Default::default()
    };
    let mut launcher = crate::launcher::Launcher::fixture();
    launcher.connection = Some(home_backend.clone());
    launcher.server_id = Some("srv-home".into());
    launcher.connection_generation = 1;
    launcher.version_meta = Some(stale.clone());
    let profile = RemoteServerProfile {
        id: "srv-remote".into(),
        name: "Studio".into(),
        base_url: "https://studio.local:9899".into(),
        skip_tls_verify: false,
        tls_pin: None,
        ssh: None,
        extra: Default::default(),
    };
    crate::launcher::saved_server::activate(
        &mut launcher,
        Some(crate::launcher::saved_server::Selection::fixture_connected(
            profile,
            remote_backend,
            "srv-remote-id".into(),
        )),
    );
    s.screen = crate::Screen::Launcher(Box::new(launcher));
    crate::settings::fixture_config_doc(
        &mut s,
        serde_json::json!({ "settings": { "multiBackend": true } }),
    );

    // First poll detects stale pre-toggle meta while multiBackend=true and starts re-probe
    // without clobbering existing home_server.version_meta while in flight.
    assert!(poll_home_meta(&mut s));
    assert!(s.version_refresh.home_flight.is_some());
    assert_eq!(
        crate::launcher::saved_server::host_version_meta(s.screen.launcher().unwrap()),
        Some(&stale),
        "re-probing must preserve existing home version_meta while in flight"
    );

    let deadline = Instant::now() + Duration::from_secs(30);
    while !crate::launcher::saved_server::host_version_meta(s.screen.launcher().unwrap())
        .is_some_and(VersionMeta::allows_saved_profile_open)
    {
        assert!(
            Instant::now() < deadline,
            "home_server version_meta never updated after multi_backend re-probe"
        );
        poll_home_meta(&mut s);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        crate::launcher::saved_server::host_version_meta(s.screen.launcher().unwrap())
            .is_some_and(VersionMeta::allows_server_add)
    );
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn home_meta_retries_transient_failure_with_bounded_backoff_and_succeeds() {
    use codenomad_client::settings::servers::RemoteServerProfile;

    let mut retries = 0;
    assert_eq!(next_home_retry_delay_ms(&mut retries), Some(2_000));
    assert_eq!(next_home_retry_delay_ms(&mut retries), Some(4_000));
    assert_eq!(next_home_retry_delay_ms(&mut retries), Some(8_000));
    assert_eq!(next_home_retry_delay_ms(&mut retries), Some(16_000));
    assert_eq!(next_home_retry_delay_ms(&mut retries), None);

    let mut s = crate::init();
    let home_backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let home_id = home_backend.client_id.clone();
    let remote_backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:10/").unwrap();
    let mut launcher = crate::launcher::Launcher::fixture();
    launcher.connection = Some(home_backend);
    launcher.server_id = Some("srv-home".into());
    launcher.connection_generation = 1;
    launcher.version_meta = None;
    let profile = RemoteServerProfile {
        id: "srv-remote".into(),
        name: "Studio".into(),
        base_url: "https://studio.local:9899".into(),
        skip_tls_verify: false,
        tls_pin: None,
        ssh: None,
        extra: Default::default(),
    };
    crate::launcher::saved_server::activate(
        &mut launcher,
        Some(crate::launcher::saved_server::Selection::fixture_connected(
            profile,
            remote_backend,
            "srv-remote-id".into(),
        )),
    );
    s.screen = crate::Screen::Launcher(Box::new(launcher));
    crate::settings::fixture_config_doc(
        &mut s,
        serde_json::json!({ "settings": { "multiBackend": true } }),
    );

    // Seed an in-flight home probe that fails transiently (`None`).
    s.version_refresh.home_owner = Some((home_id.clone(), true));
    let (cancel, _cancelled) = bounded(1);
    let (send, reply) = bounded(1);
    send.try_send(None).unwrap();
    s.version_refresh.home_flight = Some((home_id.clone(), cancel, reply));

    assert!(
        poll_home_meta(&mut s),
        "transient home /api/meta failure must schedule a bounded retry"
    );
    assert_eq!(s.version_refresh.home_retry_count, 1);
    assert!(s.version_refresh.home_flight.is_some());

    // Deliver a valid VersionMeta on the retry flight -> populates home_server and resets retry count.
    let expected = VersionMeta::fixture_local_servers();
    let (cancel2, _cancelled2) = bounded(1);
    let (send2, reply2) = bounded(1);
    send2.try_send(Some(expected.clone())).unwrap();
    s.version_refresh.home_flight = Some((home_id, cancel2, reply2));

    assert!(poll_home_meta(&mut s));
    assert_eq!(s.version_refresh.home_retry_count, 0);
    assert_eq!(
        crate::launcher::saved_server::host_version_meta(s.screen.launcher().unwrap()),
        Some(&expected)
    );
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn releases_for_this_computer_stay_followed_while_a_saved_server_is_shown() {
    let mut s = crate::init();
    let mut launcher = crate::launcher::Launcher::fixture();
    launcher.connection =
        Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    launcher.server_id = Some("srv-home".into());
    launcher.version_meta = Some(VersionMeta {
        update_feed: Some("stable".into()),
        ..VersionMeta::fixture_local_servers()
    });
    launcher.show_fixture_remote();
    s.screen = crate::Screen::Launcher(Box::new(launcher));
    poll_home_meta(&mut s);
    assert!(s.version_refresh.home_flight.is_some());

    let id = s.version_refresh.home_owner.clone().unwrap().0;
    let (cancel, _cancelled) = bounded(1);
    let (send, reply) = bounded(1);
    send.try_send(None).unwrap();
    s.version_refresh.home_flight = Some((id, cancel, reply));
    poll_home_meta(&mut s);
    assert!(
        s.version_refresh.home_flight.is_some(),
        "one failed read must not end the refresh"
    );
}
