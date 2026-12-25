//! `POST /api/session/:id/shell` and remote-control admission tests.
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    extract::State,
    http::{StatusCode as Status, header},
    middleware::from_fn_with_state,
    response::Response,
    routing::any,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::{Harness, enc};
use crate::{
    auth::{Principal, devices, remote, tls},
    opencode::SESSION_LOCATED_ELSEWHERE,
    opencode_proxy as proxy,
    worktrees::fence,
};

#[tokio::test]
async fn only_an_accepted_message_moves_its_conversation_to_its_tab() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("last-tab").await;
    let send = || {
        let body = br#"{"text":"hello"}"#.to_vec();
        let path = "/api/session/ses_shell_owned/prompt";
        let request = h.post_req(path, None, Some("application/json"), Some(body), None);
        proxy::relay(State(h.app.clone()), request)
    };
    let noted = || h.app.native_browser.last_tabs.get("ses_shell_owned");
    crate::last_tab::note(&h.app, "ses_shell_owned", "another-tab");

    *h.native.upstream_error.lock().unwrap() = Some((Status::CONFLICT, json!({})));
    assert_eq!(send().await.unwrap().status(), Status::CONFLICT);
    assert_eq!(noted().as_deref(), Some("another-tab"));

    *h.native.upstream_error.lock().unwrap() = None;
    assert_eq!(send().await.unwrap().status(), Status::OK);
    assert_eq!(noted(), Some(h.ws_id.to_string()));
}

#[tokio::test]
async fn session_shell_dispatches_profile_temp_overrides_and_restores_inherited_values() {
    const CHILD: &str = "CNRS_TEST_SHELL_PROFILE_TEMP";
    const TEMP_KEYS: [&str; 3] = ["TEMP", "TMP", "TMPDIR"];
    if std::env::var_os(CHILD).is_none() {
        struct CleanupDir(std::path::PathBuf);
        impl Drop for CleanupDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let root = std::env::temp_dir().join(format!("cnrs-shell-temp-environment-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let cleanup = CleanupDir(root);
        let root = dunce::canonicalize(&cleanup.0).unwrap();
        let path = std::env::var_os("PATH").unwrap();
        let git = if cfg!(windows) { "git.exe" } else { "git" };
        let git_dir = std::env::split_paths(&path)
            .find(|dir| dir.is_absolute() && dir.join(git).is_file())
            .expect("Git is required for the linked checkout fixture");
        let test =
            concat!(module_path!(), "::session_shell_dispatches_profile_temp_overrides_and_restores_inherited_values");
        let mut child = tokio::process::Command::new(std::env::current_exe().unwrap());
        child
            .args(["--exact", test.split_once("::").unwrap().1])
            .current_dir(&root)
            .kill_on_drop(true)
            .env_clear()
            .env(CHILD, "1")
            .env("PATH", git_dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", root.join("gitconfig"));
        #[cfg(windows)]
        child.env("SYSTEMROOT", std::env::var_os("SYSTEMROOT").unwrap()).creation_flags(0x0800_0000);
        for key in TEMP_KEYS {
            let dir = root.join(key);
            std::fs::create_dir(&dir).unwrap();
            child.env(key, dir);
        }
        let output = crate::shared::test_child_output(&mut child).await.unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }

    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("shell-profile-temp").await;
    let send = |id: &'static str| {
        let h = &h;
        async move {
            h.clear_calls();
            let response = proxy::relay(
                State(h.app.clone()),
                h.post_req(
                    &format!("/api/session/{id}/shell"),
                    None,
                    Some("application/json"),
                    Some(br#"{"command":"pwd"}"#.to_vec()),
                    None,
                ),
            )
            .await
            .unwrap();
            assert_eq!(response.status(), Status::NO_CONTENT);
            let calls = h.calls();
            assert_eq!(calls.len(), 2);
            assert_eq!(calls[0].method, "PUT");
            assert_eq!(calls[0].path, format!("/api/session/{id}/environment"));
            assert_eq!(calls[1].method, "POST");
            assert_eq!(calls[1].path, format!("/api/session/{id}/shell"));
            let body: Value = serde_json::from_slice(&calls[0].body).unwrap();
            body["variables"].as_object().unwrap().clone()
        }
    };
    let config = &h.app.settings.location.config;
    let ids = ["ses_shell_owned", "ses_shell_linked"];
    let root = dunce::canonicalize(std::env::current_dir().unwrap()).unwrap();
    let mut inherited = serde_json::Map::new();
    for key in ["PATH", "GIT_CONFIG_NOSYSTEM", "GIT_CONFIG_GLOBAL"] {
        inherited.insert(key.into(), json!(std::env::var(key).unwrap()));
    }
    #[cfg(windows)]
    inherited.insert("SYSTEMROOT".into(), json!(std::env::var("SYSTEMROOT").unwrap()));
    #[cfg(target_os = "macos")]
    if let Ok(encoding) = std::env::var("__CF_USER_TEXT_ENCODING") {
        inherited.insert("__CF_USER_TEXT_ENCODING".into(), json!(encoding));
    }
    for key in TEMP_KEYS {
        inherited.insert(key.into(), json!(root.join(key)));
    }
    for id in ids {
        assert_eq!(send(id).await, inherited);
    }
    for folder in ["first-temp", "next-temp"] {
        let temp = h.root.join(folder);
        std::fs::create_dir(&temp).unwrap();
        let temp = temp.to_str().unwrap();
        std::fs::write(
            config,
            json!({"server": {"environmentVariables": {"TEMP": temp, "TMP": temp, "TMPDIR": temp}}}).to_string(),
        )
        .unwrap();
        let mut expected = inherited.clone();
        for key in TEMP_KEYS {
            expected.insert(key.into(), json!(temp));
        }
        for id in ids {
            assert_eq!(send(id).await, expected);
        }
    }
    std::fs::write(config, r#"{"server":{"environmentVariables":{}}}"#).unwrap();
    for id in ids {
        assert_eq!(send(id).await, inherited);
    }
}

#[tokio::test]
async fn session_shell_relays_with_environment_fences_and_skips_account_rotation() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("session-shell-relay").await;

    // 1. Owned root, linked worktree, and subfolder sessions succeed with 204 (both Rune {id,command} and Solid {command} shapes).
    let rune_body = serde_json::to_vec(&json!({"id": "msg_sh_1", "command": "echo hi"})).unwrap();
    let dir_q = format!("directory={}", enc(&h.root));
    let res = proxy::relay(
        State(h.app.clone()),
        h.post_req("/api/session/ses_shell_owned/shell", Some(&dir_q), Some("application/json"), Some(rune_body), None),
    )
    .await
    .unwrap();
    assert_eq!(res.status(), Status::NO_CONTENT);

    let solid_body = serde_json::to_vec(&json!({"command": "pwd"})).unwrap();
    let res = proxy::relay(
        State(h.app.clone()),
        h.post_req(
            "/api/session/ses_shell_linked/shell",
            None,
            Some("application/json"),
            Some(solid_body.clone()),
            None,
        ),
    )
    .await
    .unwrap();
    assert_eq!(res.status(), Status::NO_CONTENT);

    let res = proxy::relay(
        State(h.app.clone()),
        h.post_req("/api/session/ses_shell_sub/shell", None, Some("application/json"), Some(solid_body.clone()), None),
    )
    .await
    .unwrap();
    assert_eq!(res.status(), Status::NO_CONTENT);

    let calls = h.calls();
    // Each shell call runs PUT /environment then POST /shell, and NEVER touches /api/provider or /api/credential.
    assert_eq!(calls.len(), 6);
    assert_eq!((calls[0].method.as_str(), calls[0].path.as_str()), ("PUT", "/api/session/ses_shell_owned/environment"));
    assert_eq!((calls[1].method.as_str(), calls[1].path.as_str()), ("POST", "/api/session/ses_shell_owned/shell"));
    assert_eq!(
        serde_json::from_slice::<Value>(&calls[1].body).unwrap(),
        json!({"id": "msg_sh_1", "command": "echo hi"})
    );
    assert_eq!(
        (calls[2].method.as_str(), calls[2].path.as_str()),
        ("PUT", "/api/session/ses_shell_linked/environment")
    );
    assert_eq!((calls[3].method.as_str(), calls[3].path.as_str()), ("POST", "/api/session/ses_shell_linked/shell"));
    assert_eq!((calls[4].method.as_str(), calls[4].path.as_str()), ("PUT", "/api/session/ses_shell_sub/environment"));
    assert_eq!((calls[5].method.as_str(), calls[5].path.as_str()), ("POST", "/api/session/ses_shell_sub/shell"));

    // 2. Environment sync failure returns 502 session_environment_failed with x-codenomad-before-dispatch: 1 and never dispatches /shell.
    h.clear_calls();
    *h.native.fail_environment.lock().unwrap() = true;
    let res = proxy::relay(
        State(h.app.clone()),
        h.post_req(
            "/api/session/ses_shell_owned/shell",
            None,
            Some("application/json"),
            Some(solid_body.clone()),
            None,
        ),
    )
    .await
    .unwrap();
    assert_eq!(res.status(), Status::BAD_GATEWAY);
    assert_eq!(res.headers().get("x-codenomad-before-dispatch").and_then(|v| v.to_str().ok()), Some("1"));
    let body: Value = serde_json::from_slice(&axum::body::to_bytes(res.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(body["error"], "session_environment_failed");
    assert_eq!(h.calls().len(), 1, "only environment PUT ran; /shell was not dispatched");
    *h.native.fail_environment.lock().unwrap() = false;

    // 3. Refusals carry x-codenomad-before-dispatch: 1 and never reach native /shell.
    h.clear_calls();
    let assert_pre_dispatch = |res: Response, expected: Status| {
        assert_eq!(res.status(), expected);
        assert_eq!(res.headers().get("x-codenomad-before-dispatch").and_then(|v| v.to_str().ok()), Some("1"));
        res
    };

    // Foreign session -> 403 SESSION_LOCATED_ELSEWHERE
    let res = assert_pre_dispatch(
        proxy::relay(
            State(h.app.clone()),
            h.post_req(
                "/api/session/ses_shell_foreign/shell",
                None,
                Some("application/json"),
                Some(solid_body.clone()),
                None,
            ),
        )
        .await
        .unwrap(),
        Status::FORBIDDEN,
    );
    let body: Value = serde_json::from_slice(&axum::body::to_bytes(res.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(body["reason"], SESSION_LOCATED_ELSEWHERE);

    // Foreign ?directory -> 403
    let foreign_q = format!("directory={}", enc(&h.foreign));
    assert_pre_dispatch(
        proxy::relay(
            State(h.app.clone()),
            h.post_req(
                "/api/session/ses_shell_owned/shell",
                Some(&foreign_q),
                Some("application/json"),
                Some(solid_body.clone()),
                None,
            ),
        )
        .await
        .unwrap(),
        Status::FORBIDDEN,
    );

    // Schedule carriers (id prefix, marker, RPC owned=true) + carrier metadata in body -> 403
    for carrier_sid in ["ses_cn_schedule_1", "ses_shell_carrier_marker", "ses_shell_carrier_rpc"] {
        assert_pre_dispatch(
            proxy::relay(
                State(h.app.clone()),
                h.post_req(
                    &format!("/api/session/{carrier_sid}/shell"),
                    None,
                    Some("application/json"),
                    Some(solid_body.clone()),
                    None,
                ),
            )
            .await
            .unwrap(),
            Status::FORBIDDEN,
        );
    }
    assert_pre_dispatch(
        proxy::relay(
            State(h.app.clone()),
            h.post_req(
                "/api/session/ses_shell_owned/shell",
                None,
                Some("application/json"),
                Some(serde_json::to_vec(&json!({"command":"echo","metadata":{"automation":true}})).unwrap()),
                None,
            ),
        )
        .await
        .unwrap(),
        Status::FORBIDDEN,
    );

    // Non-JSON / non-object body -> 400
    assert_pre_dispatch(
        proxy::relay(
            State(h.app.clone()),
            h.post_req("/api/session/ses_shell_owned/shell", None, Some("text/plain"), Some(b"echo hi".to_vec()), None),
        )
        .await
        .unwrap(),
        Status::BAD_REQUEST,
    );

    // Worktree deletion fence -> 409
    let key = fence::identity(&h.linked);
    let _block = fence::try_block(std::slice::from_ref(&key)).unwrap();
    assert_pre_dispatch(
        proxy::relay(
            State(h.app.clone()),
            h.post_req(
                "/api/session/ses_shell_linked/shell",
                None,
                Some("application/json"),
                Some(solid_body.clone()),
                None,
            ),
        )
        .await
        .unwrap(),
        Status::CONFLICT,
    );
    drop(_block);

    // Blank-session cleanup fence -> 409
    let _cleanup = h.app.session_cleanup.enter_cleanup("ses_shell_owned").unwrap();
    assert_pre_dispatch(
        proxy::relay(
            State(h.app.clone()),
            h.post_req(
                "/api/session/ses_shell_owned/shell",
                None,
                Some("application/json"),
                Some(solid_body.clone()),
                None,
            ),
        )
        .await
        .unwrap(),
        Status::CONFLICT,
    );
    drop(_cleanup);

    // Cancelled principal before dispatch -> 401 with x-codenomad-before-dispatch: 1
    let mut cancelled_req = h.post_req(
        "/api/session/ses_shell_owned/shell",
        None,
        Some("application/json"),
        Some(solid_body.clone()),
        None,
    );
    let tok = CancellationToken::new();
    tok.cancel();
    cancelled_req.extensions_mut().insert(Principal(tok));
    assert_pre_dispatch(proxy::relay(State(h.app.clone()), cancelled_req).await.unwrap(), Status::UNAUTHORIZED);

    assert!(h.calls().is_empty(), "none of the rejected shell requests may reach native upstream");

    // 4. In-flight /shell holds worktree deletion fence and session_cleanup guard even after observer detaches.
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    *h.native.stall_route.lock().unwrap() =
        Some(("/api/session/ses_shell_owned/shell".into(), entered.clone(), release.clone()));
    let app = h.app.clone();
    let req = h.post_req("/api/session/ses_shell_owned/shell", None, Some("application/json"), Some(solid_body), None);
    let handle = tokio::spawn(async move { proxy::relay(State(app), req).await });
    tokio::time::timeout(Duration::from_secs(2), entered.notified()).await.unwrap();
    handle.abort();
    let _ = handle.await;
    assert!(h.app.session_cleanup.enter_cleanup("ses_shell_owned").is_none(), "cleanup guard must stay held");
    let root_key = fence::identity(&h.root);
    let deletion = fence::block(std::slice::from_ref(&root_key));
    tokio::pin!(deletion);
    assert!(futures_util::poll!(&mut deletion).is_pending(), "worktree deletion fence must stay held");
    release.notify_waiters();
    assert!(tokio::time::timeout(Duration::from_secs(2), deletion).await.unwrap().is_ok());
    assert!(h.app.session_cleanup.enter_cleanup("ses_shell_owned").is_some());
    *h.native.stall_route.lock().unwrap() = None;
}

#[tokio::test]
async fn remote_control_admits_mcp_plugin_and_session_shell_for_paired_devices_and_refuses_unpaired() {
    let _git = crate::git::test_git_serial().await;
    let direct = Harness::new("shell-proxy-remote").await;
    let ingress_h = Harness::new_with_ingress("shell-proxy-remote-ingress", true).await;

    let origin = "https://10.0.0.5:9898";
    let host = "10.0.0.5:9898";
    for (ingress, is_server) in [(false, false), (false, true), (true, false), (true, true)] {
        let h = if ingress { &ingress_h } else { &direct };
        let payload = if ingress {
            axum::body::Bytes::new()
        } else {
            axum::body::Bytes::from(format!(r#"{{"origin":"{origin}"}}"#))
        };
        let issued = devices::issue(State(h.app.clone()), payload).await;
        assert_eq!(issued.status(), Status::OK);
        let body = axum::body::to_bytes(issued.into_body(), 4096).await.unwrap();
        let link: Value = serde_json::from_slice(&body).unwrap();
        let code = link["url"].as_str().unwrap().strip_prefix(&format!("{origin}/remote-pair#")).unwrap().to_owned();

        let channel = tls::Channel {
            origin: origin.to_owned(),
            origins: Arc::from([origin.to_owned()]),
            ingress,
            socket: CancellationToken::new(),
            principal: Arc::new(Mutex::new(None)),
        };
        let router = crate::auth::remote_routes()
            .route("/workspaces/{id}/instance/{*route}", any(proxy::relay))
            .layer(from_fn_with_state((h.app.clone(), None), remote::admit))
            .layer(axum::Extension(channel))
            .with_state(h.app.clone());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let base = format!("http://{addr}");

        // Unpaired browser calls to MCP/plugin routes and /shell are rejected with 401; /shell carries before-dispatch header.
        if !is_server {
            let unauth_mcp = client
                .post(format!("{base}/workspaces/{}/instance/api/experimental/mcp/srv/connect", h.ws_id))
                .header(header::HOST, host)
                .header(header::ORIGIN, origin)
                .send()
                .await
                .unwrap();
            assert_eq!(unauth_mcp.status(), Status::UNAUTHORIZED);

            let unauth_plug = client
                .post(format!("{base}/workspaces/{}/instance/api/plugin/check", h.ws_id))
                .header(header::HOST, host)
                .header(header::ORIGIN, origin)
                .json(&json!({"target": "pkg@1"}))
                .send()
                .await
                .unwrap();
            assert_eq!(unauth_plug.status(), Status::UNAUTHORIZED);

            let unauth = client
                .post(format!("{base}/workspaces/{}/instance/api/session/ses_shell_owned/shell", h.ws_id))
                .header(header::HOST, host)
                .header(header::ORIGIN, origin)
                .json(&json!({"command": "echo no"}))
                .send()
                .await
                .unwrap();
            assert_eq!(unauth.status(), Status::UNAUTHORIZED);
            assert_eq!(unauth.headers().get("x-codenomad-before-dispatch").and_then(|v| v.to_str().ok()), Some("1"));
        }

        let cookie = if is_server {
            let paired = client
                .post(format!("{base}/api/remote-control/server-pair"))
                .header(header::HOST, host)
                .header("x-codenomad-server-pairing", "1")
                .header(header::CONTENT_TYPE, "application/json")
                .body(json!({"code": code, "hostName": "peer-host"}).to_string())
                .send()
                .await
                .unwrap();
            assert_eq!(paired.status(), Status::OK);
            let cred = paired.json::<Value>().await.unwrap()["credential"].as_str().unwrap().to_owned();
            format!("{}={cred}", devices::COOKIE)
        } else {
            let paired = client
                .post(format!("{base}/api/remote-control/pair"))
                .header(header::HOST, host)
                .header(header::ORIGIN, origin)
                .json(&json!({"code": code}))
                .send()
                .await
                .unwrap();
            assert_eq!(paired.status(), Status::OK);
            paired.headers()[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().to_owned()
        };

        let send = |builder: reqwest::RequestBuilder| {
            let b = builder.header(header::HOST, host).header(header::COOKIE, cookie.as_str());
            if is_server { b.header("x-codenomad-server-request", "1") } else { b.header(header::ORIGIN, origin) }
        };

        let mcp_res =
            send(client.post(format!("{base}/workspaces/{}/instance/api/experimental/mcp/srv/connect", h.ws_id)))
                .send()
                .await
                .unwrap();
        assert_eq!(mcp_res.status(), Status::OK);

        let plug_res = send(client.post(format!("{base}/workspaces/{}/instance/api/plugin/check", h.ws_id)))
            .json(&json!({"target": "pkg@1"}))
            .send()
            .await
            .unwrap();
        assert_eq!(plug_res.status(), Status::OK);

        let shell_res =
            send(client.post(format!("{base}/workspaces/{}/instance/api/session/ses_shell_owned/shell", h.ws_id)))
                .json(&json!({"id": "msg_remote_1", "command": "echo ok"}))
                .send()
                .await
                .unwrap();
        assert_eq!(shell_res.status(), Status::NO_CONTENT);

        server.abort();
    }
}
