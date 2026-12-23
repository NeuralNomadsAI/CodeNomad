use super::storage::{SyncMode, sync_from_disk};
use super::*;
use crate::auth::tls::Channel;
use axum::{
    Extension,
    body::Bytes,
    extract::{Path as RoutePath, Request, State},
    http::header,
};
use std::sync::Arc;

mod regression;

#[tokio::test]
async fn regression_devices_direct_link_expires_before_the_next_sweep() {
    let dir = crate::shared::test_dir("direct-link-expiry");
    let origin = "https://devices.example.test";
    let devices = open_for_test(&dir, origin.into(), vec![origin.into()]);
    let app = test_app(&dir, devices.clone());
    let link = devices.lock().unwrap().issue_with_base(Some(origin.into()), origin).unwrap();
    let active = status(State(app.clone()), None).await.0;
    assert!(link["id"].is_string() && active["directPairingId"] == link["id"]);
    devices.lock().unwrap().pairing.as_mut().unwrap().until = Instant::now();
    let expired = status(State(app), None).await.0;
    assert_eq!(expired.get("directPairingId"), Some(&Value::Null));
    assert!(expired.get("tunnelPairingId").is_none());
    let _ = fs::remove_dir_all(dir);
}

#[tokio::test]
async fn diagnostic_read_after_external_write() {
    let dir = crate::shared::test_dir("registry-read");
    let origin = "https://devices.example.test";
    let open = || open_for_test(&dir, origin.into(), vec![origin.into()]);
    let counter = test_app(&dir, open());
    let rows = test_app(&dir, open());
    let writer = open();
    let file = writer.lock().unwrap().file.clone();
    let now = Timestamp::now().to_string();
    writer
        .lock()
        .unwrap()
        .mutate_persisted(|doc| {
            doc.devices.push(Device {
                id: Uuid::new_v4(),
                name: "Fixture".into(),
                token_hash: "0".repeat(64),
                created_at: now.clone(),
                last_seen_at: now,
                origin: Some(origin.into()),
                server: false,
                approved_by: None,
                invitation: None,
                push_epoch: None,
            });
        })
        .unwrap();
    let disk = fs::read(&file).unwrap();
    assert_eq!(Devices::read_disk(&file).unwrap().unwrap().devices.len(), 1);
    async fn read(counter: &Shared, rows: &Shared) -> (u64, usize) {
        let count = status(State(counter.clone()), None).await.0["pairedDevices"].as_u64().unwrap();
        let response = list(State(rows.clone())).await;
        let bytes = axum::body::to_bytes(response.into_body(), 32768).await.unwrap();
        (count, serde_json::from_slice::<Value>(&bytes).unwrap()["devices"].as_array().unwrap().len())
    }
    let before = read(&counter, &rows).await;
    sync_from_disk(&counter, SyncMode::Sweep).await;
    sync_from_disk(&rows, SyncMode::Sweep).await;
    let after = read(&counter, &rows).await;
    assert_eq!(fs::read(&file).unwrap(), disk);
    assert_eq!(after, (1, 1));
    assert_eq!(before, after, "same file, independent status/list readers, before vs after sync");

    fs::write(&file, b"{").unwrap();
    assert_eq!(read(&counter, &rows).await, (1, 1), "keep the last readable inventory");
    let gate = counter.devices.as_ref().unwrap().lock().unwrap().persist_gate.clone();
    let held = gate.lock().await;
    assert!(futures_util::poll!(Box::pin(sync_from_disk(&counter, SyncMode::Sweep))).is_ready());
    let mut pending = Box::pin(read(&counter, &rows));
    assert!(futures_util::poll!(pending.as_mut()).is_pending());
    fs::remove_file(&file).unwrap();
    drop(held);
    assert_eq!(pending.await, (0, 0), "read the deletion after the writer releases the gate");
    fs::write(&file, disk).unwrap();
    assert_eq!(read(&counter, &rows).await, (1, 1), "same bytes restored after deletion");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn pairing_evicts_the_oldest_existing_device_even_when_all_are_recent() {
    let make_device = |seconds_ago| {
        let timestamp = (Timestamp::now() - SignedDuration::from_secs(seconds_ago)).to_string();
        Device {
            id: Uuid::new_v4(),
            name: "Fixture".into(),
            token_hash: String::new(),
            created_at: timestamp.clone(),
            last_seen_at: timestamp,
            origin: None,
            push_epoch: None,
            server: false,
            approved_by: None,
            invitation: None,
        }
    };
    let mut doc = Document { devices: (1..=32).map(make_device).collect(), ..Default::default() };
    let newest = doc.devices[0].id;
    let oldest = doc.devices.last().unwrap().id;
    let pairing = make_device(60);
    let pairing_id = pairing.id;
    assert_eq!(doc.add_device(pairing), Some(oldest));
    assert_eq!(doc.devices[0].id, newest);
    assert_eq!(doc.devices.last().unwrap().id, pairing_id);
}

#[test]
fn expired_and_wrong_channel_codes_never_persist() {
    let doc = Document { version: 1, route: "test".into(), ..Default::default() };
    let mut devices = Devices::new(
        "not-used".into(),
        doc,
        false,
        "https://localhost:1234".into(),
        vec!["https://localhost:1234".into()],
        true,
        false,
    );
    let until = Instant::now() - Duration::from_secs(1);
    devices.pairing = Some(Pairing { hash: hash("fixture"), until, origin: None, id: None });
    assert!(matches!(devices.prepare_exchange("fixture", "Device".into(), None, true, false), Ok(Err("expired"))));
    devices.pairing.as_mut().unwrap().until = Instant::now() + Duration::from_secs(1);
    assert!(matches!(
        devices.prepare_exchange("fixture", "Device".into(), Some("https://other.invalid"), true, false),
        Ok(Err("channel not active"))
    ));
    assert!(devices.doc.devices.is_empty());
    assert!(devices.pairing.is_some());
    // Administrator policy or a pending revocation fails the exchange (the handler answers
    // 503) instead of reporting an invalid code, and keeps the pending link.
    devices.revocation_locked = true;
    assert!(devices.exchange("fixture", "Device".into(), None, true, false).is_err());
    devices.revocation_locked = false;
    devices.disabled_by_admin = true;
    assert!(devices.exchange("fixture", "Device".into(), None, true, false).is_err());
    assert!(devices.pairing.is_some());
}

#[test]
fn server_paired_device_persists_server_flag_distinct_from_browser() {
    let dir = std::env::temp_dir().join(format!("cn-devices-test-{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("remote-control.json");
    let doc = Document { version: 1, route: "test".into(), ..Default::default() };
    fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
    let mut devices = Devices::new(
        path.clone(),
        doc,
        false,
        "https://localhost:1234".into(),
        vec!["https://localhost:1234".into()],
        true,
        false,
    );

    devices.pairing = Some(Pairing {
        hash: hash("browser-code"),
        until: Instant::now() + Duration::from_secs(60),
        origin: None,
        id: None,
    });
    let (browser_pub, _, evicted) =
        devices.exchange("browser-code", "Browser".into(), None, true, false).unwrap().unwrap();
    assert_eq!(evicted, None);
    let browser_id = Uuid::parse_str(browser_pub["id"].as_str().unwrap()).unwrap();
    assert!(!devices.is_server_device(browser_id));

    devices.pairing = Some(Pairing {
        hash: hash("server-code"),
        until: Instant::now() + Duration::from_secs(60),
        origin: None,
        id: None,
    });
    let (server_pub, _, evicted) = devices.exchange("server-code", "Host".into(), None, true, true).unwrap().unwrap();
    assert_eq!(evicted, None);
    let server_id = Uuid::parse_str(server_pub["id"].as_str().unwrap()).unwrap();
    assert!(devices.is_server_device(server_id));

    let reloaded: Document = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let reloaded_devices = Devices::new(
        path,
        reloaded,
        false,
        "https://localhost:1234".into(),
        vec!["https://localhost:1234".into()],
        true,
        false,
    );
    assert!(!reloaded_devices.is_server_device(browser_id));
    assert!(reloaded_devices.is_server_device(server_id));
    let _ = fs::remove_dir_all(&dir);
}

fn test_app(dir: &Path, devices: Arc<Lock<Devices>>) -> Shared {
    let auth = crate::auth::Auth::new(crate::auth::Settings {
        username: "fixture".into(),
        password: None,
        file: None,
        cookie: "fixture".into(),
        token: false,
        managed_local: false,
        skip: true,
        idle: Duration::from_secs(60),
        absolute: Duration::from_secs(60),
    })
    .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
        dir.join("config.yaml").to_str().unwrap(),
    ));
    let native = crate::opencode::Native::test_connection(([127, 0, 0, 1], 9).into());
    Arc::new(crate::App::new(
        auth,
        0,
        dir.to_owned(),
        dir.to_owned(),
        false,
        settings,
        Value::Null,
        native,
        PathBuf::new(),
        Some(devices),
        crate::files::watch::Watches::new(tx),
    ))
}

#[tokio::test]
async fn invitation_lookup_overflow_does_not_wait_on_the_registry() {
    let dir = crate::shared::test_dir("invite-lookup-limit");
    let origin = "https://example.test";
    let devices = open_ingress_for_test(&dir, origin.into());
    let app = test_app(&dir, devices.clone());
    let link = invitations::create(&devices, origin, "Ada".into(), 7).await.unwrap();
    let url = reqwest::Url::parse(link["url"].as_str().unwrap()).unwrap();
    let (gate, lookups) = {
        let d = devices.lock().unwrap();
        (d.persist_gate.clone(), d.invitation_lookups.clone())
    };
    let held = gate.lock_owned().await;
    let attempt = |code: &str| {
        let channel = Channel {
            origin: origin.into(),
            origins: Arc::from(vec![origin.into()]),
            ingress: true,
            socket: CancellationToken::new(),
            principal: Default::default(),
        };
        let req = Request::post("/api/remote-control/pair")
            .body(axum::body::Body::from(json!({"code": code}).to_string()))
            .unwrap();
        exchange(State(app.clone()), Extension(channel), req)
    };
    let wrong = "A".repeat(32);
    for _ in 0..INVITATION_LOOKUP_LIMIT {
        let mut pending = Box::pin(attempt(&wrong));
        assert!(futures_util::poll!(pending.as_mut()).is_pending());
        // Cancel the requester while its detached lookup is waiting for the registry.
    }
    let response = tokio::time::timeout(Duration::from_secs(2), attempt(&wrong)).await.unwrap();
    assert_eq!(response.status(), Status::TOO_MANY_REQUESTS);
    assert!(response.headers().contains_key(header::RETRY_AFTER));

    drop(held);
    drop(
        tokio::time::timeout(Duration::from_secs(2), lookups.acquire_many(INVITATION_LOOKUP_LIMIT as u32))
            .await
            .unwrap()
            .unwrap(),
    );
    {
        let mut d = devices.lock().unwrap();
        for _ in 0..11 {
            d.failure();
        }
    }
    assert_eq!(attempt(url.fragment().unwrap()).await.status(), Status::OK);
    drop(app);
    fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn revoking_and_evicting_devices_revokes_previews() {
    let dir = crate::shared::test_dir("devices-revoke-preview");
    let origin = "https://192.168.1.50:9898".to_owned();
    let devices = open_for_test(&dir, origin.clone(), vec![origin.clone()]);
    let app = test_app(&dir, devices);

    // 1. Explicit revocation increments the device's preview logout epoch.
    let revoked_id = {
        let mut d = app.devices.as_ref().unwrap().lock().unwrap();
        d.pairing = Some(Pairing {
            hash: hash("revoke-code"),
            until: Instant::now() + Duration::from_secs(60),
            origin: Some(origin.clone()),
            id: None,
        });
        let (pub_doc, _, _) = d.exchange("revoke-code", "Phone".into(), Some(&origin), false, false).unwrap().unwrap();
        Uuid::parse_str(pub_doc["id"].as_str().unwrap()).unwrap()
    };
    assert_eq!(app.previews.logout_epoch(revoked_id), 0);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/api/storage/state/ui", listener.local_addr().unwrap());
    let routes = crate::settings::routes()
        .layer(axum::Extension(crate::auth::remote::BrowserDevice(revoked_id)))
        .with_state(app.clone());
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let client = reqwest::Client::new();
    let tabs = json!({"os":"android","open":[{"path":"/project"}]});
    let response = client.patch(&url).json(&json!({"deviceTabs":{"mobile":tabs}})).send().await.unwrap();
    assert_eq!(response.status(), Status::OK);
    let own: Value = client.get(&url).send().await.unwrap().json().await.unwrap();
    assert_eq!(own["deviceTabs"]["mobile"]["deviceName"], "Phone");
    let state = || app.settings.owner(crate::settings::Kind::State, "ui");
    assert_eq!(state()["deviceTabs"][revoked_id.to_string()], tabs);
    let other = client.patch(&url).json(&json!({"deviceTabs":{"computer":tabs}})).send().await.unwrap();
    assert!(!other.status().is_success());
    server.abort();
    let resp = revoke(State(app.clone()), RoutePath(revoked_id.to_string())).await;
    assert_eq!(resp.status(), Status::NO_CONTENT);
    assert_eq!(state()["deviceTabs"], json!({}));
    assert_eq!(app.previews.logout_epoch(revoked_id), 1);

    // 2. At the 32-device cap, an in-memory touch keeps the oldest on disk paired.
    let recently_seen_id = Uuid::new_v4();
    let least_recent_id = Uuid::new_v4();
    let recently_seen_token = "a".repeat(43);
    {
        let mut d = app.devices.as_ref().unwrap().lock().unwrap();
        let base = Timestamp::now() - SignedDuration::from_secs(60);
        d.mutate_persisted(|doc| {
            doc.devices.clear();
            for i in 0..32usize {
                let ts = crate::shared::time::rfc3339_millis(base + SignedDuration::from_secs(i as i64));
                doc.devices.push(Device {
                    id: match i {
                        0 => recently_seen_id,
                        1 => least_recent_id,
                        _ => Uuid::new_v4(),
                    },
                    name: format!("Device {i}"),
                    token_hash: if i == 0 { hex(&hash(&recently_seen_token)) } else { hex(&hash(&format!("tok-{i}"))) },
                    created_at: ts.clone(),
                    last_seen_at: ts,
                    origin: Some(origin.clone()),
                    push_epoch: None,
                    server: false,
                    approved_by: None,
                    invitation: None,
                });
            }
        })
        .unwrap();
        d.written.insert(recently_seen_id, Instant::now());
        d.pairing = Some(Pairing {
            hash: hash("evict-code"),
            until: Instant::now() + Duration::from_secs(60),
            origin: Some(origin.clone()),
            id: None,
        });
    }
    let registry = app.devices.as_ref().unwrap();
    let (id, principal) = authenticate_async(registry, &recently_seen_token, Some(&origin), false).await.unwrap();
    assert_eq!(id, recently_seen_id);
    assert_eq!(app.previews.logout_epoch(least_recent_id), 0);
    let channel = Channel {
        origin: origin.clone(),
        origins: Arc::from(vec![origin.clone()]),
        ingress: false,
        socket: CancellationToken::new(),
        principal: Arc::new(std::sync::Mutex::new(None)),
    };
    let req = Request::builder()
        .method(axum::http::Method::POST)
        .uri("/api/remote-control/pair")
        .header(header::USER_AGENT, "Chrome/")
        .body(axum::body::Body::from(r#"{"code":"evict-code"}"#))
        .unwrap();
    let exchanged = exchange(State(app.clone()), Extension(channel), req).await;
    assert_eq!(exchanged.status(), Status::OK);
    assert_eq!(app.previews.logout_epoch(least_recent_id), 1);
    assert_eq!(app.previews.logout_epoch(recently_seen_id), 0);
    assert!(!principal.is_cancelled());
    assert!(registry.lock().unwrap().is_paired(recently_seen_id, Some(&origin)));

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "current_thread")]
async fn device_registry_lock_does_not_block_reactor_and_preserves_concurrent_revocation() {
    let dir = crate::shared::test_dir("devices-nonblocking");
    let origin = "https://192.168.1.50:9898".to_owned();
    let devices = open_for_test(&dir, origin.clone(), vec![origin.clone()]);
    let (file, device_id, token) = {
        let mut d = devices.lock().unwrap();
        d.pairing = Some(Pairing {
            hash: hash("concurrent-code"),
            until: Instant::now() + Duration::from_secs(60),
            origin: Some(origin.clone()),
            id: None,
        });
        let (pub_doc, token, _) =
            d.exchange("concurrent-code", "Phone".into(), Some(&origin), false, false).unwrap().unwrap();
        let id = Uuid::parse_str(pub_doc["id"].as_str().unwrap()).unwrap();
        (d.file.clone(), id, token)
    };

    // Hold the OS registry lock while launching an async persistence mutation on a
    // current_thread Tokio runtime: if lock_registry_file ran inline, this would deadlock.
    let held = lock_registry_file(&file).unwrap();
    let persist_task = {
        let devices = devices.clone();
        tokio::spawn(async move { set_starts_on_launch_async(&devices, true).await })
    };
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert!(!persist_task.is_finished(), "persistence must wait on spawn_blocking while OS lock is held");

    // Record an in-memory pending revocation while `persist_task` is blocked on the OS lock;
    // committing `persist_task` must never resurrect the revoked device or drop its pending mark.
    {
        let mut d = devices.lock().unwrap();
        d.doc.devices.retain(|x| x.id != device_id);
        d.drop_principal(device_id);
        d.pending_revocations.insert(device_id, json!({"id": device_id, "revocationPending": true}));
    }

    drop(held);
    tokio::time::timeout(Duration::from_secs(5), persist_task).await.unwrap().unwrap().unwrap();

    {
        let d = devices.lock().unwrap();
        assert!(d.starts_on_launch());
        assert!(!d.is_paired(device_id, Some(&origin)), "revoked device must not be resurrected");
        assert!(d.pending_revocations.contains_key(&device_id), "pending revocation must survive");
    }
    assert!(authenticate_async(&devices, &token, Some(&origin), false).await.is_none());

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "current_thread")]
async fn revoke_immediately_revokes_previews_and_cancelled_set_previews_commits_side_effects() {
    let dir = crate::shared::test_dir("devices-cancel-safe");
    let origin = "https://192.168.1.50:9898".to_owned();
    let devices = open_for_test(&dir, origin.clone(), vec![origin.clone()]);
    let auth = crate::auth::Auth::new(crate::auth::Settings {
        username: "fixture".into(),
        password: None,
        file: None,
        cookie: "fixture".into(),
        token: false,
        managed_local: false,
        skip: true,
        idle: Duration::from_secs(60),
        absolute: Duration::from_secs(60),
    })
    .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
        dir.join("config.yaml").to_str().unwrap(),
    ));
    let native = crate::opencode::Native::test_connection(([127, 0, 0, 1], 9).into());
    let app = Arc::new(crate::App::new(
        auth,
        0,
        dir.clone(),
        dir.clone(),
        false,
        settings,
        Value::Null,
        native,
        PathBuf::new(),
        Some(devices.clone()),
        crate::files::watch::Watches::new(tx),
    ));
    let (file, device_id) = {
        let mut d = devices.lock().unwrap();
        d.pairing = Some(Pairing {
            hash: hash("cancel-revoke-code"),
            until: Instant::now() + Duration::from_secs(60),
            origin: Some(origin.clone()),
            id: None,
        });
        let (pub_doc, _, _) =
            d.exchange("cancel-revoke-code", "Phone".into(), Some(&origin), false, false).unwrap().unwrap();
        (d.file.clone(), Uuid::parse_str(pub_doc["id"].as_str().unwrap()).unwrap())
    };

    // 1. `revoke` cuts off device previews immediately before awaiting disk persistence.
    let held = lock_registry_file(&file).unwrap();
    let revoke_task = tokio::spawn(revoke(State(app.clone()), RoutePath(device_id.to_string())));
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert!(!revoke_task.is_finished(), "revoke must wait on disk persistence while OS lock is held");
    assert_eq!(app.previews.logout_epoch(device_id), 1, "preview revocation must not wait for disk I/O");
    drop(held);
    let resp = tokio::time::timeout(Duration::from_secs(5), revoke_task).await.unwrap().unwrap();
    assert_eq!(resp.status(), Status::NO_CONTENT);

    // 2. Dropping `set_previews(false)` mid-I/O keeps `persist_gate` held until blocking I/O
    //    finishes and still commits `previews: false` to memory.
    let gate = devices.lock().unwrap().persist_gate.clone();
    let held = lock_registry_file(&file).unwrap();
    let previews_task = tokio::spawn(set_previews(State(app.clone()), Bytes::from_static(br#"{"enabled":false}"#)));
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert!(gate.try_lock().is_err(), "detached persistence task must hold persist_gate");
    previews_task.abort();
    let _ = previews_task.await;
    assert!(gate.try_lock().is_err(), "cancelling HTTP handler must not release persist_gate mid-I/O");
    drop(held);
    let _settled = tokio::time::timeout(Duration::from_secs(5), gate.lock()).await.unwrap();
    assert!(!devices.lock().unwrap().previews_allowed(), "memory must reflect persisted previews=false");

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn sync_from_disk_propagates_revocation_and_preview_policy_across_processes() {
    let dir = crate::shared::test_dir("rc-cross-process-sync");
    let origin = "https://phone.example.test".to_owned();
    let devices_a = open_for_test(&dir, origin.clone(), vec![origin.clone()]);
    let devices_b = open_for_test(&dir, origin.clone(), vec![origin.clone()]);
    let app_a = test_app(&dir, devices_a.clone());
    let app_b = test_app(&dir, devices_b.clone());

    // Process A pairs a device; Process B picks it up via disk sync and opens a live principal.
    let (device_id, token) = {
        let mut d = devices_a.lock().unwrap();
        d.pairing = Some(Pairing {
            hash: hash("sync-pair-code"),
            until: Instant::now() + Duration::from_secs(60),
            origin: Some(origin.clone()),
            id: None,
        });
        let (pub_doc, tok, _) =
            d.exchange("sync-pair-code", "Phone".into(), Some(&origin), false, false).unwrap().unwrap();
        (Uuid::parse_str(pub_doc["id"].as_str().unwrap()).unwrap(), tok)
    };
    sync_from_disk(&app_b, SyncMode::Sweep).await;
    let (auth_id, cancel_b) =
        authenticate_async(&devices_b, &token, Some(&origin), false).await.expect("device admitted in B");
    assert_eq!(auth_id, device_id);
    assert!(!cancel_b.is_cancelled());
    assert_eq!(app_b.previews.logout_epoch(device_id), 0);

    // Process A revokes the device; Process B cancels its live token, previews and admission.
    let resp = revoke(State(app_a.clone()), RoutePath(device_id.to_string())).await;
    assert_eq!(resp.status(), Status::NO_CONTENT);
    sync_from_disk(&app_b, SyncMode::Sweep).await;
    assert!(cancel_b.is_cancelled(), "revoked device stream token must cancel in sibling process");
    assert_eq!(app_b.previews.logout_epoch(device_id), 1, "revoked device previews must revoke in sibling process");
    assert!(!devices_b.lock().unwrap().is_paired(device_id, Some(&origin)));
    assert!(devices_b.lock().unwrap().paired_name(device_id).is_none());

    // Process A pairs a second device and expires it on disk; Process B must not resurrect it.
    let (device2_id, token2) = {
        let mut d = devices_a.lock().unwrap();
        d.pairing = Some(Pairing {
            hash: hash("sync-pair-code-2"),
            until: Instant::now() + Duration::from_secs(60),
            origin: Some(origin.clone()),
            id: None,
        });
        let (pub_doc, tok, _) =
            d.exchange("sync-pair-code-2", "Tablet".into(), Some(&origin), false, false).unwrap().unwrap();
        (Uuid::parse_str(pub_doc["id"].as_str().unwrap()).unwrap(), tok)
    };
    sync_from_disk(&app_b, SyncMode::Sweep).await;
    let (_, cancel_b2) =
        authenticate_async(&devices_b, &token2, Some(&origin), false).await.expect("device 2 admitted in B");
    assert!(!cancel_b2.is_cancelled());
    devices_a
        .lock()
        .unwrap()
        .mutate_persisted(|doc| {
            doc.devices.iter_mut().find(|d| d.id == device2_id).unwrap().last_seen_at = "2020-01-01T00:00:00Z".into();
        })
        .unwrap();
    sync_from_disk(&app_b, SyncMode::Sweep).await;
    assert!(cancel_b2.is_cancelled(), "device expired on disk must not be resurrected by local touch");
    assert_eq!(app_b.previews.logout_epoch(device2_id), 1);
    assert!(!devices_b.lock().unwrap().is_paired(device2_id, Some(&origin)));

    // Process A disables previews; Process B updates previews_allowed via disk sync.
    let resp = set_previews(State(app_a.clone()), Bytes::from_static(br#"{"enabled":false}"#)).await;
    assert_eq!(resp.status(), Status::OK);
    sync_from_disk(&app_b, SyncMode::Sweep).await;
    assert!(!devices_b.lock().unwrap().previews_allowed());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn sweep_interval_backs_off_when_local_idle_and_accelerates_on_active_pairing() {
    let dir = crate::shared::test_dir("rc-sweep-idle");
    let local =
        Devices::open_with_policy(dir.join("remote-control-devices.json"), String::new(), Vec::new(), false, false)
            .unwrap();
    assert!(!local.needs_fast_sweep());
    assert!(!local.has_remote_surface());
    assert_eq!(
        storage::sweep_interval(local.needs_fast_sweep(), local.has_remote_surface()),
        None,
        "idle local-only registry must park with zero periodic ticks"
    );

    let origin = "https://phone.example.test".to_owned();
    let mut remote = Devices::open_with_policy(
        dir.join("remote-control-devices.json"),
        origin.clone(),
        vec![origin.clone()],
        false,
        false,
    )
    .unwrap();
    assert!(!remote.needs_fast_sweep());
    assert!(remote.has_remote_surface());
    assert_eq!(
        storage::sweep_interval(remote.needs_fast_sweep(), remote.has_remote_surface()),
        Some(Duration::from_secs(1)),
        "remote-capable idle registry keeps 1 s cross-process sync without 250 ms polling"
    );

    remote.issue_with_base(Some(origin.clone()), &origin).unwrap();
    assert!(remote.needs_fast_sweep());
    assert_eq!(
        storage::sweep_interval(remote.needs_fast_sweep(), remote.has_remote_surface()),
        Some(Duration::from_millis(250)),
        "active pairing immediately restores 250 ms expiry cadence"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test(start_paused = true)]
async fn devices_sweep_parks_with_zero_ticks_when_local_only_and_idle() {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    let dir = crate::shared::test_dir("rc-sweep-park");
    let devices = Arc::new(Lock::new(
        Devices::open_with_policy(dir.join("remote-control-devices.json"), String::new(), Vec::new(), false, false)
            .unwrap(),
    ));
    let app = test_app(&dir, Arc::clone(&devices));
    let stop = CancellationToken::new();
    let ticks = Arc::new(AtomicUsize::new(0));
    let task = tokio::spawn({
        let app = Arc::clone(&app);
        let stop = stop.clone();
        let ticks = Arc::clone(&ticks);
        async move {
            storage::sweep_with_hook(app, stop, move || {
                ticks.fetch_add(1, SeqCst);
            })
            .await;
        }
    });
    let yield_few = || async {
        for _ in 0..4 {
            tokio::task::yield_now().await;
        }
    };

    yield_few().await;
    tokio::time::advance(Duration::from_secs(60)).await;
    yield_few().await;
    assert_eq!(ticks.load(SeqCst), 0, "local-only idle device sweep must perform zero ticks");

    // Notifying wakes immediately (e.g. when a remote surface or pairing starts).
    devices.lock().unwrap().notify_sweep();
    yield_few().await;
    assert_eq!(ticks.load(SeqCst), 1);

    // Still local-only and idle: another 60 s triggers zero further ticks.
    tokio::time::advance(Duration::from_secs(60)).await;
    yield_few().await;
    assert_eq!(ticks.load(SeqCst), 1);

    stop.cancel();
    task.await.unwrap();
    let _ = fs::remove_dir_all(&dir);
}
