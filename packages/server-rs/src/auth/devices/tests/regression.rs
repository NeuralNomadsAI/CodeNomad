use super::*;

const ORIGIN: &str = "https://devices.example.test";

fn host(dir: &Path) -> Shared {
    let devices = open_for_test(dir, ORIGIN.into(), vec![ORIGIN.into()]);
    crate::config::with_serve_for_test(|| test_app(dir, devices))
}

async fn pair(app: &Shared, agent: &str) -> String {
    app.devices.as_ref().unwrap().lock().unwrap().pairing = Some(Pairing {
        hash: hash("fixture"),
        until: Instant::now() + Duration::from_secs(60),
        origin: Some(ORIGIN.into()),
        id: None,
    });
    let channel = Channel {
        origin: ORIGIN.into(),
        origins: Arc::from(vec![ORIGIN.into()]),
        ingress: false,
        socket: Default::default(),
        principal: Default::default(),
    };
    let request = Request::post("/api/remote-control/pair")
        .header(header::USER_AGENT, agent)
        .body(axum::body::Body::from(r#"{"code":"fixture"}"#))
        .unwrap();
    let response = exchange(State(app.clone()), Extension(channel), request).await;
    assert_eq!(response.status(), Status::OK);
    let body = axum::body::to_bytes(response.into_body(), 4096).await.unwrap();
    serde_json::from_slice::<Value>(&body).unwrap()["device"]["id"].as_str().unwrap().to_owned()
}

async fn inventory(app: &Shared) -> (u64, Vec<String>) {
    let count = status(State(app.clone()), None).await.0["pairedDevices"].as_u64().unwrap();
    let response = list(State(app.clone())).await;
    assert_eq!(response.status(), Status::OK);
    let body = axum::body::to_bytes(response.into_body(), 32768).await.unwrap();
    let rows = serde_json::from_slice::<Value>(&body).unwrap();
    let names = rows["devices"].as_array().unwrap().iter().map(|d| d["name"].as_str().unwrap().to_owned()).collect();
    (count, names)
}

#[tokio::test]
async fn regression_devices_refresh_reads_shared_inventory_after_pairing_and_removal() {
    let dir = crate::shared::test_dir("devices-shared");
    let writer = host(&dir);
    let reader = host(&dir);
    assert_eq!(inventory(&reader).await, (0, vec![]));
    let id = pair(&writer, "Linux Firefox/120").await;
    let after_add = inventory(&reader).await;
    let fresh = host(&dir);
    let expected_add = inventory(&fresh).await;
    assert_eq!(expected_add, (1, vec!["Linux · Firefox".to_owned()]));

    assert_eq!(revoke(State(writer), RoutePath(id)).await.status(), Status::NO_CONTENT);
    let after_remove = inventory(&fresh).await;
    let expected_remove = inventory(&host(&dir)).await;
    assert_eq!(expected_remove, (0, vec![]));
    drop((reader, fresh));
    let _ = fs::remove_dir_all(dir);
    assert_eq!((after_add, after_remove), (expected_add, expected_remove));
}

#[tokio::test]
async fn regression_devices_remote_inventory_invalidated_on_pairing_and_removal() {
    let dir = crate::shared::test_dir("devices-invalidation");
    let app = host(&dir);
    pair(&app, "Linux Firefox/120").await;
    let stream = app.events.subscribe();
    let invalidated = || {
        let mut changed = false;
        while let crate::events::Next::Frame(frame) = app.events.pop(&stream) {
            let event: Value = serde_json::from_str(&frame).unwrap();
            changed |= event["type"] == "remoteControl.deviceRequestsChanged";
        }
        changed
    };
    approval::changed(&app);
    assert!(invalidated(), "the subscription must receive the approval snapshot invalidation");

    let id = pair(&app, "Android Chrome/120").await;
    let on_add = invalidated();
    assert_eq!(inventory(&app).await.0, 2);
    assert_eq!(revoke(State(app.clone()), RoutePath(id)).await.status(), Status::NO_CONTENT);
    let on_remove = invalidated();
    assert_eq!(inventory(&app).await.0, 1);
    drop(app);
    let _ = fs::remove_dir_all(dir);
    assert_eq!((on_add, on_remove), (true, true), "remote inventory invalidations (pair, revoke)");
}

#[tokio::test]
async fn regression_devices_native_pairing_names_the_app_and_distinguishes_the_browser() {
    let dir = crate::shared::test_dir("devices-native-label");
    let app = host(&dir);
    pair(&app, "Android Chrome/120").await;
    pair(&app, "CodeNomad (Android)").await;
    let (_, names) = inventory(&app).await;
    drop(app);
    let _ = fs::remove_dir_all(dir);
    assert_eq!(names, ["Android · Chrome", "Android · CodeNomad"]);
}

#[tokio::test]
async fn regression_devices_accept_explicit_device_name_and_support_durable_rename() {
    let dir = crate::shared::test_dir("devices-rename");
    let app = host(&dir);
    app.devices.as_ref().unwrap().lock().unwrap().pairing = Some(Pairing {
        hash: hash("fixture"),
        until: Instant::now() + Duration::from_secs(60),
        origin: Some(ORIGIN.into()),
        id: None,
    });
    let channel = Channel {
        origin: ORIGIN.into(),
        origins: Arc::from(vec![ORIGIN.into()]),
        ingress: false,
        socket: Default::default(),
        principal: Default::default(),
    };
    let request = Request::post("/api/remote-control/pair")
        .header(header::USER_AGENT, "CodeNomad (Android)")
        .body(axum::body::Body::from(r#"{"code":"fixture","deviceName":"  Xiaomi   14  "}"#))
        .unwrap();
    let response = exchange(State(app.clone()), Extension(channel), request).await;
    assert_eq!(response.status(), Status::OK);
    let body = axum::body::to_bytes(response.into_body(), 4096).await.unwrap();
    let parsed: Value = serde_json::from_slice(&body).unwrap();
    let id = parsed["device"]["id"].as_str().unwrap().to_owned();
    assert_eq!(parsed["device"]["name"], "Xiaomi 14");

    // Rename persists across fresh reload.
    let renamed = rename(
        State(app.clone()),
        RoutePath(id.clone()),
        axum::body::Bytes::from_static(br#"{"name":"Pascal Xiaomi 14"}"#),
    )
    .await;
    assert_eq!(renamed.status(), Status::OK);
    let fresh = host(&dir);
    assert_eq!(inventory(&fresh).await, (1, vec!["Pascal Xiaomi 14".to_owned()]));

    // Validation rejections.
    assert_eq!(
        rename(State(app.clone()), RoutePath(id.clone()), axum::body::Bytes::from_static(br#"{"name":"   "}"#))
            .await
            .status(),
        Status::BAD_REQUEST
    );
    assert_eq!(
        rename(State(app.clone()), RoutePath(id.clone()), axum::body::Bytes::from_static(br#"{"name":"a\nb"}"#))
            .await
            .status(),
        Status::BAD_REQUEST
    );
    assert_eq!(
        rename(
            State(app.clone()),
            RoutePath(Uuid::new_v4().to_string()),
            axum::body::Bytes::from_static(br#"{"name":"Missing"}"#),
        )
        .await
        .status(),
        Status::NOT_FOUND
    );
    drop((app, fresh));
    let _ = fs::remove_dir_all(dir);
}

#[tokio::test]
async fn regression_devices_block_server_prefix_spoofing_and_preserve_legacy_server_flag() {
    let dir = crate::shared::test_dir("devices-server-prefix");
    let app = host(&dir);
    let channel = Channel {
        origin: ORIGIN.into(),
        origins: Arc::from(vec![ORIGIN.into()]),
        ingress: false,
        socket: Default::default(),
        principal: Default::default(),
    };
    app.devices.as_ref().unwrap().lock().unwrap().pairing = Some(Pairing {
        hash: hash("spoof"),
        until: Instant::now() + Duration::from_secs(60),
        origin: Some(ORIGIN.into()),
        id: None,
    });
    // Non-server client sending a reserved "CodeNomad ·" name falls back to User-Agent label.
    let request = Request::post("/api/remote-control/pair")
        .header(header::USER_AGENT, "CodeNomad (Android)")
        .body(axum::body::Body::from(r#"{"code":"spoof","deviceName":"CodeNomad · EvilHost"}"#))
        .unwrap();
    let response = exchange(State(app.clone()), Extension(channel), request).await;
    assert_eq!(response.status(), Status::OK);
    let body = axum::body::to_bytes(response.into_body(), 4096).await.unwrap();
    let parsed: Value = serde_json::from_slice(&body).unwrap();
    let client_id = Uuid::parse_str(parsed["device"]["id"].as_str().unwrap()).unwrap();
    assert_eq!(parsed["device"]["name"], "Android · CodeNomad");
    assert!(!app.devices.as_ref().unwrap().lock().unwrap().is_server_device(client_id));

    // Renaming a non-server device to a reserved server prefix is rejected.
    let bad_rename = rename(
        State(app.clone()),
        RoutePath(client_id.to_string()),
        axum::body::Bytes::from_static(r#"{"name":"CodeNomad · Escalated"}"#.as_bytes()),
    )
    .await;
    assert_eq!(bad_rename.status(), Status::BAD_REQUEST);
    assert!(!app.devices.as_ref().unwrap().lock().unwrap().is_server_device(client_id));

    // Legacy server device (server: false, name: "CodeNomad · legacy-box") preserves server status on rename.
    let legacy_id = Uuid::new_v4();
    let (mut legacy_device, _) = make_device("CodeNomad · legacy-box".into(), Some(ORIGIN), false, None).unwrap();
    legacy_device.id = legacy_id;
    app.devices
        .as_ref()
        .unwrap()
        .lock()
        .unwrap()
        .mutate_persisted(|doc| doc.devices.push(legacy_device.clone()))
        .unwrap();
    assert!(app.devices.as_ref().unwrap().lock().unwrap().is_server_device(legacy_id));
    let ok_rename = rename(
        State(app.clone()),
        RoutePath(legacy_id.to_string()),
        axum::body::Bytes::from_static(br#"{"name":"Proxmox LXC 202"}"#),
    )
    .await;
    assert_eq!(ok_rename.status(), Status::OK);
    assert!(app.devices.as_ref().unwrap().lock().unwrap().is_server_device(legacy_id));
    let fresh = host(&dir);
    assert!(fresh.devices.as_ref().unwrap().lock().unwrap().is_server_device(legacy_id));
    drop((app, fresh));
    let _ = fs::remove_dir_all(dir);
}

#[tokio::test]
async fn regression_device_rename_emits_ui_state_changed_only_when_device_tabs_exist_and_name_changes() {
    let dir = crate::shared::test_dir("devices-rename-tabs-sse");
    let app = host(&dir);
    let sub = app.events.subscribe();

    let (with_tabs, _) = make_device("Pixel 9".into(), Some(ORIGIN), false, None).unwrap();
    let (without_tabs, _) = make_device("iPad".into(), Some(ORIGIN), false, None).unwrap();
    let with_tabs_id = with_tabs.id;
    let without_tabs_id = without_tabs.id;
    app.devices
        .as_ref()
        .unwrap()
        .lock()
        .unwrap()
        .mutate_persisted(|doc| {
            doc.devices.push(with_tabs.clone());
            doc.devices.push(without_tabs.clone());
        })
        .unwrap();
    assert!(
        app.settings
            .patch(
                crate::settings::Kind::State,
                "ui",
                &json!({"deviceTabs": { (with_tabs_id.to_string()): {"os": "android", "rows": {}} }}),
            )
            .is_ok()
    );

    let drain_ui_state_events = |sub: &Arc<crate::events::Sub>| -> usize {
        let mut count = 0;
        while let crate::events::Next::Frame(frame) = app.events.pop(sub) {
            if let Ok(event) = serde_json::from_str::<Value>(&frame)
                && event["type"] == "storage.stateChanged"
                && event["owner"] == "ui"
            {
                count += 1;
            }
        }
        count
    };
    let _ = drain_ui_state_events(&sub);

    // 1) Renaming a device that has deviceTabs emits storage.stateChanged for owner "ui".
    let res = rename(
        State(app.clone()),
        RoutePath(with_tabs_id.to_string()),
        axum::body::Bytes::from_static(br#"{"name":"Pixel Pro"}"#),
    )
    .await;
    assert_eq!(res.status(), Status::OK);
    assert_eq!(drain_ui_state_events(&sub), 1);

    // 2) No-op rename (same name) emits no storage.stateChanged.
    let noop = rename(
        State(app.clone()),
        RoutePath(with_tabs_id.to_string()),
        axum::body::Bytes::from_static(br#"{"name":"Pixel Pro"}"#),
    )
    .await;
    assert_eq!(noop.status(), Status::OK);
    assert_eq!(drain_ui_state_events(&sub), 0);

    // 3) Renaming a device without deviceTabs emits no storage.stateChanged.
    let other = rename(
        State(app.clone()),
        RoutePath(without_tabs_id.to_string()),
        axum::body::Bytes::from_static(br#"{"name":"iPad Pro"}"#),
    )
    .await;
    assert_eq!(other.status(), Status::OK);
    assert_eq!(drain_ui_state_events(&sub), 0);

    app.events.unsubscribe(&sub);
    drop(app);
    let _ = fs::remove_dir_all(dir);
}
