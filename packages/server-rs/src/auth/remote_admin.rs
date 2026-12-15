//! Paired-server administration marker, route predicate, and middleware tests.
use axum::http::Method;

/// Host-only remote gate matching `packages/server/src/remote-control/gate.ts`'s `isHostOnlyPath`.
pub(super) fn is_host_only_path(path: &str, method: &Method) -> bool {
    // Paired browsers can clear their device cookie.
    if path == "/api/auth/logout" && *method == Method::POST {
        return false;
    }
    // `REMOTE_MANAGEMENT_READS`: the status is the one management read open to devices.
    if matches!(*method, Method::GET | Method::HEAD) && path == "/api/remote-control/status" {
        return false;
    }
    if matches!(
        path,
        "/login"
            | "/api/auth/login"
            | "/api/auth/token"
            | "/api/auth/password"
            | "/api/auth/logout"
            | "/api/opencode/logs"
            | "/api/server/update"
            | "/api/server/restart"
    ) || (path.starts_with("/api/auth/") && path != "/api/auth/status")
    {
        return true;
    }
    const LOCAL_ONLY_PREFIXES: &[&str] = &[
        "/auth/",
        "/api/backends/",
        "/api/remote-control/",
        "/api/remote-proxy/",
        "/api/remote-servers/",
        "/api/opencode-plugin/",
        "/sidecars/",
        "/previews/",
        "/api/push/",
    ];
    LOCAL_ONLY_PREFIXES.iter().any(|prefix| path.starts_with(prefix) || path == prefix.trim_end_matches('/'))
}

/// Strips server-administration capability metadata before sending `/api/meta` to non-`ServerAdmin`
/// remote callers (paired browsers, mobile clients, or remote browsers relayed through a paired host).
pub(crate) fn strip_server_admin_meta(meta: &mut serde_json::Value) {
    if let Some(obj) = meta.as_object_mut() {
        obj.remove("serverSelfUpdate");
    }
    if let Some(caps) = meta.get_mut("capabilities").and_then(serde_json::Value::as_array_mut) {
        caps.retain(|c| c != "server-self-update" && c != "server-restart");
    }
}

/// Marker inserted on requests authenticated as a paired CodeNomad server (`server: true`).
#[derive(Clone, Copy)]
pub(crate) struct ServerAdmin;

/// Host administration routes admitted for a paired CodeNomad server (`server: true`) while
/// remaining host-only for paired browsers.
pub(crate) fn is_server_admin_route(method: &Method, path: &str) -> bool {
    let effective = if *method == Method::HEAD { "GET" } else { method.as_str() };
    match (effective, path) {
        ("GET", "/api/opencode/logs")
        | ("GET", "/api/remote-control/devices")
        | ("POST", "/api/remote-control/pairings")
        | ("PUT", "/api/remote-control/previews")
        | ("GET" | "POST", "/api/server/update")
        | ("POST", "/api/server/restart") => true,
        ("DELETE" | "PATCH", p) => p
            .strip_prefix("/api/remote-control/devices/")
            .is_some_and(|id| !id.is_empty() && !id.contains('/') && uuid::Uuid::parse_str(id).is_ok()),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::{self, devices, remote, tls};
    use axum::{
        Extension,
        extract::State,
        http::{StatusCode as Status, header},
        middleware::from_fn_with_state,
    };
    use serde_json::json;
    use std::{path::PathBuf, sync::Arc};
    use tokio_util::sync::CancellationToken;

    #[test]
    fn server_admin_routes_stay_host_only_for_browsers_and_exclude_tunnel_controls() {
        let valid_device = "/api/remote-control/devices/00000000-0000-0000-0000-000000000001";
        for (method, path) in [
            (Method::GET, "/api/opencode/logs"),
            (Method::GET, "/api/remote-control/devices"),
            (Method::DELETE, valid_device),
            (Method::PATCH, valid_device),
            (Method::POST, "/api/remote-control/pairings"),
            (Method::PUT, "/api/remote-control/previews"),
            (Method::GET, "/api/server/update"),
            (Method::POST, "/api/server/update"),
            (Method::POST, "/api/server/restart"),
        ] {
            assert!(is_server_admin_route(&method, path), "{method} {path} should be server-admin");
            assert!(is_host_only_path(path, &method), "{method} {path} must remain host-only for browsers");
            assert!(!remote::in_catalog(&method, path), "{method} {path} must not be in general catalog");
        }
        for (method, path) in [
            (Method::POST, "/api/remote-control/start"),
            (Method::POST, "/api/remote-control/stop"),
            (Method::PUT, "/api/remote-control/direct"),
            (Method::DELETE, "/api/remote-control/devices/not-a-uuid"),
            (Method::GET, "/api/servers"),
            (Method::GET, "/api/server/restart"),
        ] {
            assert!(!is_server_admin_route(&method, path), "{method} {path} must not be server-admin");
        }
    }

    #[tokio::test]
    async fn server_admin_middleware_admits_paired_server_and_blocks_paired_browser() {
        let dir = crate::shared::test_dir("server-admin-e2e");
        let origin = "https://10.0.0.9:9898";
        let origins = vec![origin.to_owned()];
        let devices = devices::open_for_test(&dir, origin.to_owned(), origins.clone());
        let auth_svc = auth::Auth::new(auth::Settings {
            username: "fixture".into(),
            password: None,
            file: None,
            cookie: "fixture".into(),
            token: false,
            managed_local: false,
            skip: true,
            idle: std::time::Duration::from_secs(60),
            absolute: std::time::Duration::from_secs(60),
        })
        .unwrap();
        let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
            dir.join("config.yaml").to_str().unwrap(),
        ));
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        let native = crate::opencode::Native::test_connection(([127, 0, 0, 1], 9).into());
        let app = Arc::new(crate::App::new(
            auth_svc,
            0,
            dir.clone(),
            dir.clone(),
            false,
            settings,
            serde_json::Value::Null,
            native,
            PathBuf::new(),
            Some(devices),
            crate::files::watch::Watches::new(tx),
        ));

        let issue_code = |app: Arc<crate::App>| async move {
            let issued =
                devices::issue(State(app), axum::body::Bytes::from(format!(r#"{{"origin":"{origin}"}}"#))).await;
            assert_eq!(issued.status(), Status::OK);
            let body = axum::body::to_bytes(issued.into_body(), 4096).await.unwrap();
            let link: serde_json::Value = serde_json::from_slice(&body).unwrap();
            link["url"].as_str().unwrap().strip_prefix(&format!("{origin}/remote-pair#")).unwrap().to_owned()
        };

        let make_router = |app: Arc<crate::App>| {
            let channel = tls::Channel {
                origin: origin.to_owned(),
                origins: Arc::from(vec![origin.to_owned()]),
                ingress: false,
                socket: CancellationToken::new(),
                principal: Arc::new(std::sync::Mutex::new(None)),
            };
            auth::routes()
                .merge(auth::remote_routes())
                .merge(crate::host::upgrade::routes(CancellationToken::new()))
                .layer(from_fn_with_state((app.clone(), None), remote::admit))
                .layer(Extension(channel))
                .with_state(app)
        };

        let srv_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let srv_addr = srv_listener.local_addr().unwrap();
        let srv_task = tokio::spawn(axum::serve(srv_listener, make_router(app.clone())).into_future());

        let brw_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let brw_addr = brw_listener.local_addr().unwrap();
        let brw_task = tokio::spawn(axum::serve(brw_listener, make_router(app.clone())).into_future());

        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let srv_base = format!("http://{srv_addr}");
        let brw_base = format!("http://{brw_addr}");

        let srv_code = issue_code(app.clone()).await;
        let srv_pair = client
            .post(format!("{srv_base}/api/remote-control/server-pair"))
            .header(header::HOST, "10.0.0.9:9898")
            .header("x-codenomad-server-pairing", "1")
            .json(&json!({"code": srv_code, "hostName": "desktop-pc"}))
            .send()
            .await
            .unwrap();
        assert_eq!(srv_pair.status(), Status::OK);
        let srv_body: serde_json::Value = srv_pair.json().await.unwrap();
        let srv_cookie = format!("{}={}", auth::devices::COOKIE, srv_body["credential"].as_str().unwrap());

        let brw_code = issue_code(app.clone()).await;
        let brw_pair = client
            .post(format!("{brw_base}/api/remote-control/pair"))
            .header(header::HOST, "10.0.0.9:9898")
            .header(header::ORIGIN, origin)
            .json(&json!({"code": brw_code}))
            .send()
            .await
            .unwrap();
        assert_eq!(brw_pair.status(), Status::OK);
        let brw_cookie = brw_pair.headers()[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().to_owned();

        let srv_status: serde_json::Value = client
            .get(format!("{srv_base}/api/remote-control/status"))
            .header(header::HOST, "10.0.0.9:9898")
            .header(header::COOKIE, &srv_cookie)
            .header("x-codenomad-server-request", "1")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(srv_status["manageable"], true);
        assert_eq!(srv_status["tunnelManageable"], false);

        let srv_devices = client
            .get(format!("{srv_base}/api/remote-control/devices"))
            .header(header::HOST, "10.0.0.9:9898")
            .header(header::COOKIE, &srv_cookie)
            .header("x-codenomad-server-request", "1")
            .send()
            .await
            .unwrap();
        assert_eq!(srv_devices.status(), Status::OK);
        let srv_devices_json: serde_json::Value = srv_devices.json().await.unwrap();
        assert_eq!(srv_devices_json["devices"].as_array().unwrap().len(), 2);

        let srv_update = client
            .get(format!("{srv_base}/api/server/update"))
            .header(header::HOST, "10.0.0.9:9898")
            .header(header::COOKIE, &srv_cookie)
            .header("x-codenomad-server-request", "1")
            .send()
            .await
            .unwrap();
        assert_eq!(srv_update.status(), Status::OK);

        let srv_start = client
            .post(format!("{srv_base}/api/remote-control/start"))
            .header(header::HOST, "10.0.0.9:9898")
            .header(header::COOKIE, &srv_cookie)
            .header("x-codenomad-server-request", "1")
            .send()
            .await
            .unwrap();
        assert_eq!(srv_start.status(), Status::NOT_FOUND);

        let brw_status: serde_json::Value = client
            .get(format!("{brw_base}/api/remote-control/status"))
            .header(header::HOST, "10.0.0.9:9898")
            .header(header::COOKIE, &brw_cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(brw_status["manageable"], false);

        for (method, path) in [
            (Method::GET, "/api/remote-control/devices"),
            (Method::GET, "/api/server/update"),
            (Method::POST, "/api/server/update"),
            (Method::POST, "/api/server/restart"),
            (Method::GET, "/api/opencode/logs"),
        ] {
            let denied = client
                .request(method.clone(), format!("{brw_base}{path}"))
                .header(header::HOST, "10.0.0.9:9898")
                .header(header::ORIGIN, origin)
                .header(header::COOKIE, &brw_cookie)
                .send()
                .await
                .unwrap();
            assert_eq!(denied.status(), Status::NOT_FOUND, "browser must be denied {method} {path}");

            let spoofed = client
                .request(method.clone(), format!("{brw_base}{path}"))
                .header(header::HOST, "10.0.0.9:9898")
                .header(header::COOKIE, &brw_cookie)
                .header("x-codenomad-server-request", "1")
                .send()
                .await
                .unwrap();
            assert_eq!(spoofed.status(), Status::NOT_FOUND, "spoofed browser must be denied {method} {path}");
        }

        srv_task.abort();
        brw_task.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
