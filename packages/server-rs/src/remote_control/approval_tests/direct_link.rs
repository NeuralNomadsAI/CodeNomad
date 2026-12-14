use super::*;
use axum::{Extension, body::Body, extract::Request};

const DIRECT: &str = "https://devices.example.test";

async fn issue_direct(app: &Shared) -> Value {
    let body = Bytes::from(json!({"origin":DIRECT}).to_string());
    let (status, link) = response_json(auth::devices::issue(State(app.clone()), body).await).await;
    assert_eq!(status, Status::OK);
    link
}

fn channel() -> auth::tls::Channel {
    auth::tls::Channel {
        origin: DIRECT.into(),
        origins: Arc::from([DIRECT.into()]),
        ingress: false,
        socket: Default::default(),
        principal: Default::default(),
    }
}

fn code(link: &Value) -> &str {
    link["url"].as_str().unwrap().split_once('#').unwrap().1
}

fn check_status_only(status: &Value, link: &Value) {
    let text = status.to_string();
    assert!(!text.contains("/remote-pair") && !text.contains(code(link)));
}

#[tokio::test]
async fn regression_devices_direct_link_stopped_host_reports_active_id_then_null_after_use() {
    let dir = crate::shared::test_dir("rc-direct-link");
    let app = build_app(&dir, 0, vec![DIRECT.into()], false, true);
    let link = issue_direct(&app).await;
    let active = auth::devices::status(State(app.clone()), None).await.0;
    let remote = auth::devices::status(State(app.clone()), Some(Extension(channel()))).await.0;
    let request =
        Request::post("/api/remote-control/pair").body(Body::from(json!({"code":code(&link)}).to_string())).unwrap();
    let response = auth::devices::exchange(State(app.clone()), Extension(channel()), request).await;
    assert_eq!(response.status(), Status::OK);
    let used = auth::devices::status(State(app.clone()), None).await.0;
    let server_id = app.meta["serverId"].clone();
    app.remote_control.attach_router(Router::new());
    drop(app);
    let _ = std::fs::remove_dir_all(dir);

    assert_eq!(used["pairedDevices"], 1);
    for status in [&active, &used, &remote] {
        check_status_only(status, &link);
        assert!(status.get("tunnelPairingId").is_none());
    }
    assert_eq!(remote["manageable"], false);
    assert!(remote.get("serverId").is_none() && remote.get("directPairingId").is_none());
    let id = link["id"].as_str().expect("direct creation must return a pairing id");
    assert!(Uuid::parse_str(id).is_ok() && id != code(&link));
    for status in [&active, &used] {
        assert_eq!(status["state"], "stopped");
        assert_eq!(status["serverId"], server_id);
    }
    assert_eq!(active["directPairingId"], id);
    assert_eq!(used.get("directPairingId"), Some(&Value::Null));
}

#[tokio::test]
async fn regression_devices_direct_link_survives_tunnel_stop() {
    let fx = Fixture::with_origins(true, vec![DIRECT.into()]).await;
    let link = issue_direct(&fx.app).await;
    let active = auth::devices::status(State(fx.app.clone()), None).await.0;
    let (status, stopped) = response_json(stop_route(State(fx.app.clone())).await).await;
    assert_eq!(status, Status::OK);
    assert_eq!(active["state"], "connected");
    assert_eq!(stopped["state"], "stopped");
    for snapshot in [&active, &stopped] {
        check_status_only(snapshot, &link);
        assert!(snapshot.get("tunnelPairingId").is_none());
        assert_eq!(snapshot["serverId"], fx.app.meta["serverId"]);
        assert!(snapshot["directPairingId"].is_string() && snapshot["directPairingId"] == link["id"]);
    }
}

#[tokio::test]
async fn regression_devices_direct_link_replaced_by_another_direct_link_then_tunnel() {
    let fx = Fixture::with_origins(true, vec![DIRECT.into()]).await;
    let first = issue_direct(&fx.app).await;
    let second = issue_direct(&fx.app).await;
    let direct = auth::devices::status(State(fx.app.clone()), None).await.0;
    let (status, link) = response_json(auth::devices::issue(State(fx.app.clone()), Bytes::new()).await).await;
    assert_eq!(status, Status::OK);
    let tunnel = auth::devices::status(State(fx.app.clone()), None).await.0;
    let remote = auth::devices::status(State(fx.app.clone()), Some(Extension(channel()))).await.0;
    let (_, stopped) = response_json(stop_route(State(fx.app.clone())).await).await;

    for snapshot in [&direct, &tunnel, &remote, &stopped] {
        for issued in [&first, &second, &link] {
            check_status_only(snapshot, issued);
        }
    }
    assert!(link["id"].is_string() && tunnel["tunnelPairingId"] == link["id"]);
    assert!(remote.get("serverId").is_none() && remote.get("directPairingId").is_none());
    assert!(remote.get("tunnelPairingId").is_none() && stopped.get("tunnelPairingId").is_none());
    assert_eq!(tunnel.get("directPairingId"), Some(&Value::Null));
    assert_eq!(stopped.get("directPairingId"), Some(&Value::Null));
    assert!(first["id"].is_string() && second["id"].is_string() && first["id"] != second["id"]);
    assert_eq!(direct["directPairingId"], second["id"]);
}
