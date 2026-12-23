use super::*;
use crate::Workspace;
use axum::{
    Router,
    middleware::{from_fn, from_fn_with_state},
    routing::any,
};
use uuid::Uuid;

#[tokio::test]
async fn paired_browser_reaches_mounted_non_host_routes_while_host_only_and_server_catalog_stay_closed() {
    let dir = TempDir(crate::shared::test_dir("remote-browser-routes"));
    let root = dir.0.join("project");
    std::fs::create_dir_all(&root).unwrap();
    let root = dunce::canonicalize(&root).unwrap();
    let root_str = root.to_string_lossy().into_owned();
    let root_encoded = percent_encoding::utf8_percent_encode(&root_str, percent_encoding::NON_ALPHANUMERIC).to_string();

    let native_state = Arc::new(NativeState {
        root: root.clone(),
        foreign: root.clone(),
        calls: Mutex::new(Vec::new()),
        global_form_scopes: Mutex::new(Vec::new()),
    });
    let native_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let native_addr = native_listener.local_addr().unwrap();
    let native_task = tokio::spawn(async move {
        axum::serve(native_listener, Router::new().fallback(any(fake_native)).with_state(native_state)).await.unwrap();
    });

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    for ingress in [false, true] {
        let mode = if ingress { "ingress" } else { "direct" };
        let host = if ingress { "remote.example.test" } else { "192.168.1.55:9898" };
        let origin = format!("https://{host}");
        let origins = vec![origin.clone()];
        let mode_dir = dir.0.join(mode);
        std::fs::create_dir_all(&mode_dir).unwrap();
        let devices = if ingress {
            devices::open_ingress_for_test(&mode_dir, origin.clone())
        } else {
            devices::open_for_test(&mode_dir, origin.clone(), origins.clone())
        };
        let app = build_app(&dir.0, opencode::Native::test_connection(native_addr), devices);
        let ws_id = Uuid::new_v4();
        app.inner.lock().unwrap().workspaces.push(Workspace {
            id: ws_id,
            request_id: None,
            path: root.clone(),
            name: None,
            status: "ready",
            proxy_path: format!("/workspaces/{ws_id}/instance"),
            binary_id: PathBuf::new(),
            binary_label: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            location: json!({"directory": root}),
            temporary: None,
        });
        // Mount real 200 handlers for host-only paths absent from the shared
        // routers so the assertions below prove `auth::remote::admit` rejects them with 404.
        let host_only_probe = axum::Router::new()
            .route("/api/remote-control/start", axum::routing::post(|| async { Status::OK }))
            .route("/api/remote-control", axum::routing::delete(|| async { Status::OK }))
            .route("/sidecars/sc_1", axum::routing::get(|| async { Status::OK }))
            .route("/api/push/register", axum::routing::post(|| async { Status::OK }));
        let router = crate::shared_routes(&CancellationToken::new(), &crate::host::relaunch::ShutdownIntent::new())
            .merge(auth::remote_routes())
            .merge(host_only_probe)
            .layer(from_fn_with_state((app.clone(), None), admit))
            .layer(from_fn(per_request_channel(origin.clone(), Arc::from(origins), ingress)))
            .with_state(app.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server_task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

        let browser_cookie = pair_browser(&client, &app, &base, host, &origin, ingress).await;
        let server_cookie = pair_server_device(&client, &app, &base, host, &origin, ingress).await;

        let browser_req = |method: Method, path: String, body: Option<Value>| {
            let mut req = client
                .request(method, format!("{base}{path}"))
                .header(header::HOST, host)
                .header(header::ORIGIN, &origin)
                .header(header::COOKIE, &browser_cookie);
            if let Some(body) = body {
                req = req.json(&body);
            }
            req.send()
        };
        let server_req = |method: Method, path: String, body: Option<Value>, with_header: bool| {
            let mut req = client
                .request(method, format!("{base}{path}"))
                .header(header::HOST, host)
                .header(header::COOKIE, &server_cookie);
            if with_header {
                req = req.header("x-codenomad-server-request", "1");
            } else {
                req = req.header(header::ORIGIN, &origin);
            }
            if let Some(body) = body {
                req = req.json(&body);
            }
            req.send()
        };

        // 1. Paired browser reaches session favorites (browser-only, not in server-device CATALOG).
        let fav_list =
            browser_req(Method::GET, format!("/api/workspaces/{ws_id}/session-favorites"), None).await.unwrap();
        assert_eq!(fav_list.status(), Status::OK, "{mode} browser GET session-favorites");
        let fav_put = browser_req(
            Method::PUT,
            format!("/api/workspaces/{ws_id}/session-favorites/ses_owned"),
            Some(json!({"favorite": true})),
        )
        .await
        .unwrap();
        assert_eq!(fav_put.status(), Status::OK, "{mode} browser PUT session-favorites");

        // Server device stays 404 on browser-only session favorites (with or without server header).
        for with_header in [true, false] {
            let srv_fav_get =
                server_req(Method::GET, format!("/api/workspaces/{ws_id}/session-favorites"), None, with_header)
                    .await
                    .unwrap();
            assert_eq!(
                srv_fav_get.status(),
                Status::NOT_FOUND,
                "{mode} server GET session-favorites header={with_header}"
            );
            let srv_fav_put = server_req(
                Method::PUT,
                format!("/api/workspaces/{ws_id}/session-favorites/ses_owned"),
                Some(json!({"favorite": true})),
                with_header,
            )
            .await
            .unwrap();
            assert_eq!(
                srv_fav_put.status(),
                Status::NOT_FOUND,
                "{mode} server PUT session-favorites header={with_header}"
            );
        }

        // 2. Both paired browser and paired server device pass the remote gate on mounted CATALOG routes
        //    (automations, PATCH mission, login-start, git-branches, repository-source, filesystem folders).
        for (label, is_server) in [("browser", false), ("server", true)] {
            let send = |method: Method, path: String, body: Option<Value>| {
                if is_server { server_req(method, path, body, true) } else { browser_req(method, path, body) }
            };

            let login_read = send(Method::GET, "/api/opencode/login-start".into(), None).await.unwrap();
            assert_eq!(login_read.status(), Status::OK, "{mode} {label} GET /api/opencode/login-start");

            // Invalid payload reaches login_start::set (400), proving the remote gate admitted POST.
            let login_post =
                send(Method::POST, "/api/opencode/login-start".into(), Some(json!({"bad": true}))).await.unwrap();
            assert_eq!(login_post.status(), Status::BAD_REQUEST, "{mode} {label} POST /api/opencode/login-start");

            // Invalid payload reaches missions::run::update (400), proving the remote gate admitted PATCH.
            let mission_patch =
                send(Method::PATCH, format!("/api/workspaces/{ws_id}/missions/msn_abc123"), Some(json!({})))
                    .await
                    .unwrap();
            assert_eq!(mission_patch.status(), Status::BAD_REQUEST, "{mode} {label} PATCH mission");

            // Automations routes reach the handler (not gate-404; fake_native returns 404/empty for upstream
            // /api/automation, which automations::list maps to 200 {"automations":[]} or 400 on invalid id).
            let auto_list = send(Method::GET, format!("/api/workspaces/{ws_id}/sessions/ses_owned/automations"), None)
                .await
                .unwrap();
            assert_eq!(auto_list.status(), Status::OK, "{mode} {label} GET automations");

            for (method, path) in [
                (Method::POST, format!("/api/workspaces/{ws_id}/sessions/ses_owned/automations/bad/pause")),
                (Method::POST, format!("/api/workspaces/{ws_id}/sessions/ses_owned/automations/bad/resume")),
                (Method::DELETE, format!("/api/workspaces/{ws_id}/sessions/ses_owned/automations/bad")),
            ] {
                let res = send(method.clone(), path.clone(), None).await.unwrap();
                assert_eq!(res.status(), Status::BAD_REQUEST, "{mode} {label} {method} {path}");
            }

            // A well-formed edit reaches the handler's id check (400), proving the remote gate admitted PATCH.
            let base = json!({ "name": "n", "schedule": { "type": "at", "value": "v" }, "prompt": "p" });
            let automation_patch = send(
                Method::PATCH,
                format!("/api/workspaces/{ws_id}/sessions/ses_owned/automations/bad"),
                Some(json!({ "base": base })),
            )
            .await
            .unwrap();
            assert_eq!(automation_patch.status(), Status::BAD_REQUEST, "{mode} {label} PATCH automation");

            // Missing query reaches git handlers (400) rather than gate 404.
            let branches =
                send(Method::GET, format!("/api/workspaces/{ws_id}/git-branches?directory={root_encoded}"), None)
                    .await
                    .unwrap();
            assert_ne!(branches.status(), Status::NOT_FOUND, "{mode} {label} GET git-branches");

            let repo_source =
                send(Method::GET, format!("/api/workspaces/{ws_id}/repository-source?directory={root_encoded}"), None)
                    .await
                    .unwrap();
            assert_ne!(repo_source.status(), Status::NOT_FOUND, "{mode} {label} GET repository-source");

            // Invalid folder name reaches browse::create_folder (400), proving gate admitted POST.
            let mkdir_res =
                send(Method::POST, "/api/filesystem/folders".into(), Some(json!({ "name": "" }))).await.unwrap();
            assert_eq!(mkdir_res.status(), Status::BAD_REQUEST, "{mode} {label} POST /api/filesystem/folders");

            // Panel scripts reach extensions::scripts handlers for both paired browser and paired server device.
            let scripts_list = send(Method::GET, "/api/panel-scripts".into(), None).await.unwrap();
            assert_eq!(scripts_list.status(), Status::OK, "{mode} {label} GET /api/panel-scripts");
            for bridge in ["telegram", "discord", "slack"] {
                let status = send(Method::GET, format!("/api/{bridge}/status"), None).await.unwrap();
                assert_eq!(status.status(), Status::OK, "{mode} {label} GET {bridge} status");
                let thread = format!("/api/{bridge}/bindings/dth_missing");
                let chat = if bridge == "telegram" { "chats/1" } else { "channels/123456789012345678" };
                for (method, path) in [
                    (Method::DELETE, format!("/api/{bridge}/pairing")),
                    (Method::PUT, format!("/api/{bridge}/config")),
                    (Method::POST, format!("/api/{bridge}/pairing")),
                    (Method::PUT, thread.clone()),
                    (Method::DELETE, thread),
                    (Method::DELETE, format!("/api/{bridge}/{chat}")),
                    (Method::POST, format!("/api/{bridge}/test")),
                    (Method::DELETE, format!("/api/{bridge}/config")),
                ] {
                    let reply = send(method.clone(), path.clone(), None).await.unwrap();
                    let status = reply.status();
                    let body = reply.text().await.unwrap();
                    assert!(
                        (status.is_success() || body.contains("error")) && !body.contains("\"Not found\""),
                        "{mode} {label} {method} {path} never reached its handler: {status} {body}"
                    );
                }
            }
            let scripts_inspect =
                send(Method::POST, "/api/panel-scripts/inspect".into(), Some(json!({}))).await.unwrap();
            assert_eq!(scripts_inspect.status(), Status::BAD_REQUEST, "{mode} {label} POST /api/panel-scripts/inspect");
        }

        // 3. Strictly host-only routes remain 404 for both paired browser and paired server device.
        for (method, path) in [
            (Method::POST, "/api/remote-control/start"),
            (Method::DELETE, "/api/remote-control"),
            (Method::POST, "/api/auth/token"),
            (Method::POST, "/api/auth/password"),
            (Method::POST, "/api/auth/login"),
            (Method::GET, "/login"),
            (Method::GET, "/auth/token"),
            (Method::GET, "/sidecars/sc_1"),
            (Method::POST, "/api/push/register"),
        ] {
            assert_eq!(browser_req(method.clone(), path.into(), None).await.unwrap().status(), Status::NOT_FOUND);
            assert_eq!(server_req(method.clone(), path.into(), None, true).await.unwrap().status(), Status::NOT_FOUND);
        }
        let devices = "/api/remote-control/devices";
        assert_eq!(browser_req(Method::GET, devices.into(), None).await.unwrap().status(), Status::NOT_FOUND);
        assert_eq!(server_req(Method::GET, devices.into(), None, false).await.unwrap().status(), Status::NOT_FOUND);
        let aliases = "/api/remote-servers/ssh-hosts";
        assert_eq!(
            browser_req(Method::GET, aliases.into(), None).await.unwrap().status(),
            Status::OK,
            "{mode} paired browser may use the saved server catalog"
        );
        for with_header in [true, false] {
            assert_eq!(
                server_req(Method::GET, aliases.into(), None, with_header).await.unwrap().status(),
                Status::NOT_FOUND,
                "{mode} explicit server devices cannot use the saved server catalog"
            );
        }

        server_task.abort();
    }
    native_task.abort();
}
