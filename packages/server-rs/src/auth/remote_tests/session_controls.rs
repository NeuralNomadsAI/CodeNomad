use super::*;
use crate::Workspace;
use axum::{
    Router,
    middleware::{from_fn, from_fn_with_state},
    routing::any,
};
use uuid::Uuid;

#[tokio::test]
async fn paired_browser_and_server_device_admit_session_controls_and_reject_out_of_scope() {
    let dir = TempDir(crate::shared::test_dir("remote-b1-session-controls"));
    let root = dir.0.join("project");
    let foreign = dir.0.join("other");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&foreign).unwrap();
    let root = dunce::canonicalize(&root).unwrap();
    let foreign = dunce::canonicalize(&foreign).unwrap();
    let foreign_encoded =
        percent_encoding::utf8_percent_encode(foreign.to_str().unwrap(), percent_encoding::NON_ALPHANUMERIC)
            .to_string();

    let native_state = Arc::new(NativeState {
        root: root.clone(),
        foreign,
        calls: Mutex::new(Vec::new()),
        global_form_scopes: Mutex::new(Vec::new()),
    });
    let native_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let native_addr = native_listener.local_addr().unwrap();
    let native_for_task = Arc::clone(&native_state);
    let native_task = tokio::spawn(async move {
        axum::serve(native_listener, Router::new().fallback(any(fake_native)).with_state(native_for_task))
            .await
            .unwrap();
    });

    let host = "192.168.1.40:9898";
    let origin = format!("https://{host}");
    let origins = vec![origin.clone()];
    let devices = devices::open_for_test(&dir.0, origin.clone(), origins.clone());
    let app = build_app(&dir.0, opencode::Native::test_connection(native_addr), devices);
    let ws_id = Uuid::new_v4();
    let ws = Workspace {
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
    };
    app.inner.lock().unwrap().workspaces.push(ws.clone());

    let router = auth::remote_routes()
        .merge(crate::sessions::routes(CancellationToken::new()))
        .merge(crate::git::routes())
        .route("/workspaces/{id}/instance/{*route}", any(crate::opencode_proxy::relay))
        .layer(from_fn_with_state((app.clone(), None), admit))
        .layer(from_fn(per_request_channel(origin.clone(), Arc::from(origins), false)))
        .with_state(app.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server_task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let browser_cookie = pair_browser(&client, &app, &base, host, &origin, false).await;
    let server_cookie = pair_server_device(&client, &app, &base, host, &origin, false).await;

    let prefix = format!("{base}/workspaces/{ws_id}/instance/api/session/ses_owned");
    for (label, is_server, cookie) in [("browser", false, &browser_cookie), ("server-device", true, &server_cookie)] {
        let request = |method: Method, url: String| {
            let req = client.request(method, url).header(header::HOST, host).header(header::COOKIE, cookie);
            if is_server { req.header("x-codenomad-server-request", "1") } else { req.header(header::ORIGIN, &origin) }
        };
        let send = |method: Method, url: String, body: Option<Value>| {
            let mut req = request(method, url);
            if let Some(body) = body {
                req = req.json(&body);
            }
            req.send()
        };
        let entries = "/api/experimental/session/ses_owned/instructions/entries";
        let instructions_url = format!("{base}/workspaces/{ws_id}/instance{entries}");
        let instructions = send(Method::GET, instructions_url.clone(), None).await.unwrap();
        assert_eq!(instructions.status(), Status::OK);
        let data = instructions.json::<Value>().await.unwrap()["data"].as_array().unwrap().clone();
        assert_eq!(data.len(), if is_server { 2 } else { 1 });
        assert_eq!(data.last().unwrap()["key"], "codenomad.voice-mode");
        if !is_server {
            for method in [Method::PUT, Method::DELETE] {
                let body = (method == Method::PUT).then(|| json!({"value":"fixture voice"}));
                let memory =
                    send(method.clone(), format!("{instructions_url}/codenomad.memory"), body.clone()).await.unwrap();
                assert_eq!(memory.status(), Status::NOT_IMPLEMENTED);
                let voice =
                    send(method.clone(), format!("{instructions_url}/codenomad.voice-mode"), body).await.unwrap();
                assert_eq!(voice.status(), Status::NO_CONTENT);
                let calls = native_state.calls.lock().unwrap();
                assert!(!calls.contains(&format!("{method} {entries}/codenomad.memory")));
                assert!(calls.contains(&format!("{method} {entries}/codenomad.voice-mode")));
            }
            let large_url = format!("{instructions_url}?fixture-large=1");
            let partial = request(Method::GET, format!("{instructions_url}?fixture-partial=1"))
                .header(header::RANGE, "bytes=0-256")
                .header(header::IF_NONE_MATCH, "\"fixture\"")
                .header(header::IF_MODIFIED_SINCE, "Tue, 01 Dec 2026 12:00:00 GMT")
                .header(header::ACCEPT_ENCODING, "fixture-codec")
                .send()
                .await
                .unwrap();
            assert_eq!(partial.status(), Status::OK);
            assert_eq!(
                partial.json::<Value>().await.unwrap(),
                json!({"data":[{"key":"codenomad.voice-mode","value":"fixture voice"}]})
            );
            let redacted = send(Method::GET, large_url.clone(), None).await.unwrap();
            assert_eq!(redacted.status(), Status::OK);
            let redacted = redacted.json::<Value>().await.unwrap();
            let rows = redacted["data"].as_array().unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0]["value"].as_str().unwrap().len(), 8 * 1024 * 1024);
            assert!(
                app.settings.patch(settings::Kind::Config, "ui", &json!({"settings":{"multiBackend":true}})).is_ok()
            );
            let large = send(Method::GET, large_url, None).await.unwrap();
            assert_eq!(large.status(), Status::OK);
            let large = large.json::<Value>().await.unwrap();
            let rows = large["data"].as_array().unwrap();
            assert_eq!(rows[0], json!({"key":"codenomad.memory","value":"fixture memory"}));
            assert_eq!(rows[1]["value"].as_str().unwrap().len(), 8 * 1024 * 1024);
            assert!(
                app.settings.patch(settings::Kind::Config, "ui", &json!({"settings":{"multiBackend":false}})).is_ok()
            );
        } else {
            assert!(!crate::previews::backend::explicitly_enabled(&app));
            for method in [Method::PUT, Method::DELETE] {
                let body = (method == Method::PUT).then(|| json!({"value":"fixture memory"}));
                let response =
                    send(method.clone(), format!("{instructions_url}/codenomad.memory"), body).await.unwrap();
                assert_eq!(response.status(), Status::NO_CONTENT);
                assert!(native_state.calls.lock().unwrap().contains(&format!("{method} {entries}/codenomad.memory")));
            }
        }
        for route in ["git-stage/literal", "git-unstage/literal", "git-discard/confirmed"] {
            let response = send(
                Method::POST,
                format!("{base}/api/workspaces/{ws_id}/worktrees/root/{route}"),
                Some(json!({"paths": [], "staged": true, "alsoUnstaged": []})),
            )
            .await
            .unwrap();
            assert_eq!(response.status(), Status::BAD_REQUEST, "{label} reaches {route} path validation");
            assert_eq!(response.json::<Value>().await.unwrap()["error"], "Invalid path count");
        }

        let goals = format!("{base}/api/workspaces/{ws_id}/sessions");
        let goal = send(Method::GET, format!("{goals}/ses_owned/goal"), None).await.unwrap();
        assert_eq!(goal.status(), Status::OK, "{label} goal");
        assert_eq!(goal.headers()[header::CACHE_CONTROL], "no-store");
        assert_eq!(
            goal.json::<Value>().await.unwrap(),
            json!({"status":"goal","goal":{
                "id":"g1","objective":"Ship it","status":"paused","rounds":3,"maxRounds":12,"updatedAt":10
            }})
        );
        let foreign = send(Method::GET, format!("{goals}/ses_foreign/goal"), None).await.unwrap();
        assert_eq!(foreign.status(), Status::FORBIDDEN, "{label} foreign goal");
        let invalid = send(Method::GET, format!("{goals}/not_a_session/goal"), None).await.unwrap();
        assert_eq!(invalid.status(), Status::BAD_REQUEST);
        let overlong = send(Method::GET, format!("{goals}/ses_{}/goal", "a".repeat(97)), None).await.unwrap();
        assert_eq!(overlong.status(), Status::NOT_FOUND);
        for text in ["pause", "resume", "clear"] {
            let body = json!({"name":"goal","text":text,"delivery":"steer"});
            let command = send(Method::POST, format!("{prefix}/command"), Some(body.clone())).await.unwrap();
            assert_eq!(command.status(), Status::NO_CONTENT, "{label} goal {text}");
            let foreign = send(
                Method::POST,
                format!("{base}/workspaces/{ws_id}/instance/api/session/ses_foreign/command"),
                Some(body),
            )
            .await
            .unwrap();
            assert_eq!(foreign.status(), Status::FORBIDDEN, "{label} foreign goal {text}");
        }

        // Permission reply (B1 headline scenario)
        let perm = send(Method::POST, format!("{prefix}/permission/per_1/reply"), Some(json!({"decision": "once"})))
            .await
            .unwrap();
        assert_eq!(perm.status(), Status::NO_CONTENT, "{label} permission reply");
        let summary_resp = request(Method::GET, format!("{prefix}/permission"))
            .header("x-codenomad-permission-diff", "summary-v1")
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        assert_eq!(
            summary_resp.headers().get("x-codenomad-permission-review").and_then(|v| v.to_str().ok()),
            Some("v2"),
            "{label} permission summary advertises review v2"
        );
        let summary: Value = summary_resp.json().await.unwrap();
        let rows = summary["data"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        for row in rows {
            assert_eq!(row["metadata"]["codenomadPatchDeferred"], true);
            assert!(row["metadata"].get("diff").is_none());
        }
        let other_resp = request(Method::GET, format!("{prefix}/permission/per_other"))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        assert_eq!(
            other_resp.headers().get("x-codenomad-permission-review").and_then(|v| v.to_str().ok()),
            Some("v2"),
            "{label} permission detail advertises review v2"
        );
        let other: Value = other_resp.json().await.unwrap();
        assert_eq!(other["data"]["metadata"]["files"][0]["patch"], "b".repeat(31_000));
        let foreign = request(Method::GET, format!("{prefix}/permission/per_wrong")).send().await.unwrap();
        assert_eq!(foreign.status(), Status::NOT_FOUND);
        let other_url = format!("{prefix}/permission/per_other/reply");
        let no_proof = request(Method::POST, other_url.clone())
            .header("x-codenomad-permission-review", "v1")
            .json(&json!({"decision":"once"}))
            .send()
            .await
            .unwrap();
        assert_eq!(no_proof.status(), Status::BAD_REQUEST, "{label} Rune approval requires review proof");
        let changed = request(Method::POST, other_url.clone())
            .header("x-codenomad-permission-review", "v1")
            .header("x-codenomad-permission-diff", "none")
            .json(&json!({"decision":"once"}))
            .send()
            .await
            .unwrap();
        assert_eq!(changed.status(), Status::CONFLICT, "{label} did not approve the replaced patch");
        use sha2::{Digest, Sha256};
        let patch = format!("{:x}:{:x}", Sha256::digest("b".repeat(31_000)), Sha256::digest(b"other.rs"));
        let seen = format!("{:x}", Sha256::digest(format!("ses_owned\0per_other\0{patch}")));
        let unchanged = request(Method::POST, other_url)
            .header("x-codenomad-permission-review", "v1")
            .header("x-codenomad-permission-diff", seen)
            .json(&json!({"decision":"once"}))
            .send()
            .await
            .unwrap();
        assert_eq!(unchanged.status(), Status::NO_CONTENT, "{label} approved the reviewed patch");
        let historical =
            send(Method::POST, format!("{prefix}/permission/per_large/reply"), Some(json!({"decision": "once"})))
                .await
                .unwrap();
        assert_eq!(historical.status(), Status::BAD_GATEWAY, "{label} legacy approval retains its read bound");
        let large_rejection = request(Method::POST, format!("{prefix}/permission/per_large/reply"))
            .header("x-codenomad-permission-review", "v1")
            .json(&json!({"decision": "reject"}))
            .send()
            .await
            .unwrap();
        assert_eq!(large_rejection.status(), Status::NO_CONTENT, "{label} can reject a large patch");
        let stalled_rejection = request(Method::POST, format!("{prefix}/permission/per_stalled/reply"))
            .header("x-codenomad-permission-review", "v1")
            .json(&json!({"decision":"reject"}))
            .send()
            .await
            .unwrap();
        assert_eq!(stalled_rejection.status(), Status::NO_CONTENT, "{label} denial does not consume the patch body");

        // Question reply and reject (form cancel)
        let form_reply =
            send(Method::POST, format!("{prefix}/form/frm_1/reply"), Some(json!({"answer": {"q0": "yes"}})))
                .await
                .unwrap();
        assert_eq!(form_reply.status(), Status::NO_CONTENT, "{label} form reply");
        let form_cancel = send(Method::DELETE, format!("{prefix}/form/frm_1"), None).await.unwrap();
        assert_eq!(form_cancel.status(), Status::NO_CONTENT, "{label} form cancel");

        // Undo / redo (revert/stage + DELETE /revert)
        let undo = send(
            Method::POST,
            format!("{prefix}/revert/stage"),
            Some(json!({"messageID": "msg_1", "partID": "prt_1"})),
        )
        .await
        .unwrap();
        assert_eq!(undo.status(), Status::OK, "{label} revert/stage");
        let undo_bad_field =
            send(Method::POST, format!("{prefix}/revert/stage"), Some(json!({"messageID": "msg_1", "extra": 1})))
                .await
                .unwrap();
        assert_eq!(undo_bad_field.status(), Status::NOT_IMPLEMENTED, "{label} revert/stage rejects extra field");
        let redo = send(Method::DELETE, format!("{prefix}/revert"), None).await.unwrap();
        assert_eq!(redo.status(), Status::NO_CONTENT, "{label} delete revert");

        // Inbox list, delivery toggle (PATCH) and cancel (DELETE)
        let inbox_list = send(Method::GET, format!("{prefix}/inbox"), None).await.unwrap();
        assert_eq!(inbox_list.status(), Status::OK, "{label} inbox list");
        let inbox_steer =
            send(Method::PATCH, format!("{prefix}/inbox/inb_1"), Some(json!({"delivery": "steer"}))).await.unwrap();
        assert_eq!(inbox_steer.status(), Status::NO_CONTENT, "{label} inbox patch steer");
        let inbox_bad_delivery =
            send(Method::PATCH, format!("{prefix}/inbox/inb_1"), Some(json!({"delivery": "bogus"}))).await.unwrap();
        assert_eq!(inbox_bad_delivery.status(), Status::BAD_REQUEST, "{label} inbox patch invalid delivery");
        let inbox_extra_field =
            send(Method::PATCH, format!("{prefix}/inbox/inb_1"), Some(json!({"delivery": "queue", "extra": 1})))
                .await
                .unwrap();
        assert_eq!(inbox_extra_field.status(), Status::NOT_IMPLEMENTED, "{label} inbox patch extra field");
        let inbox_cancel = send(Method::DELETE, format!("{prefix}/inbox/inb_1"), None).await.unwrap();
        assert_eq!(inbox_cancel.status(), Status::NO_CONTENT, "{label} inbox cancel");
        let inbox_cancel_meta =
            send(Method::DELETE, format!("{prefix}/inbox/inb_1"), Some(json!({"metadata": {"schedule": true}})))
                .await
                .unwrap();
        assert_eq!(inbox_cancel_meta.status(), Status::FORBIDDEN, "{label} inbox cancel reserved metadata");

        // Fork and session delete
        let forked = send(Method::POST, format!("{prefix}/fork"), Some(json!({}))).await.unwrap();
        assert_eq!(forked.status(), Status::OK, "{label} fork");
        let deleted = send(Method::DELETE, prefix.clone(), None).await.unwrap();
        assert_eq!(deleted.status(), Status::NO_CONTENT, "{label} session delete");

        // DELETE with reserved Missions metadata is refused (403)
        let del_carrier_meta =
            send(Method::DELETE, prefix.clone(), Some(json!({"metadata": {"schedule": true}}))).await.unwrap();
        assert_eq!(del_carrier_meta.status(), Status::FORBIDDEN, "{label} session delete reserved metadata");
        let redo_carrier_meta =
            send(Method::DELETE, format!("{prefix}/revert"), Some(json!({"metadata": {"schedule": true}})))
                .await
                .unwrap();
        assert_eq!(redo_carrier_meta.status(), Status::FORBIDDEN, "{label} revert delete reserved metadata");

        // Global form reply and cancel (unscoped adds location[directory]; explicit header forwards without duplicating query; foreign refused)
        native_state.global_form_scopes.lock().unwrap().clear();
        let global_prefix = format!("{base}/workspaces/{ws_id}/instance/api/session/global/form/frm_g1");
        let global_reply =
            send(Method::POST, format!("{global_prefix}/reply"), Some(json!({"answer": {"ok": true}}))).await.unwrap();
        assert_eq!(global_reply.status(), Status::NO_CONTENT, "{label} global form reply");
        let global_cancel = send(Method::DELETE, global_prefix.clone(), None).await.unwrap();
        assert_eq!(global_cancel.status(), Status::NO_CONTENT, "{label} global form cancel");
        let owned_encoded =
            percent_encoding::utf8_percent_encode(root.to_str().unwrap(), percent_encoding::NON_ALPHANUMERIC)
                .to_string();
        let mut global_scoped = client
            .post(format!("{global_prefix}/reply"))
            .header(header::HOST, host)
            .header(header::COOKIE, cookie)
            .header("x-opencode-directory", owned_encoded.as_str())
            .json(&json!({"answer": {"ok": true}}));
        if is_server {
            global_scoped = global_scoped.header("x-codenomad-server-request", "1");
        } else {
            global_scoped = global_scoped.header(header::ORIGIN, &origin);
        }
        assert_eq!(
            global_scoped.send().await.unwrap().status(),
            Status::NO_CONTENT,
            "{label} global form owned header"
        );
        let root_str = root.to_string_lossy().into_owned();
        assert_eq!(
            *native_state.global_form_scopes.lock().unwrap(),
            vec![
                ("reply".into(), Some(root_str.clone()), None),
                ("cancel".into(), Some(root_str), None),
                ("reply".into(), None, Some(owned_encoded)),
            ],
            "{label} global form upstream location scopes"
        );
        let mut global_foreign = client
            .post(format!("{global_prefix}/reply"))
            .header(header::HOST, host)
            .header(header::COOKIE, cookie)
            .header("x-opencode-directory", foreign_encoded.as_str())
            .json(&json!({"answer": {"ok": true}}));
        if is_server {
            global_foreign = global_foreign.header("x-codenomad-server-request", "1");
        } else {
            global_foreign = global_foreign.header(header::ORIGIN, &origin);
        }
        assert_eq!(global_foreign.send().await.unwrap().status(), Status::FORBIDDEN, "{label} global form foreign dir");

        // Out-of-scope refusals: foreign session (403), unallowlisted native route (403), host management (404)
        let foreign_prefix = format!("{base}/workspaces/{ws_id}/instance/api/session/ses_foreign");
        let foreign_perm =
            send(Method::POST, format!("{foreign_prefix}/permission/per_1/reply"), Some(json!({"decision": "once"})))
                .await
                .unwrap();
        assert_eq!(foreign_perm.status(), Status::FORBIDDEN, "{label} foreign permission reply");
        let foreign_redo = send(Method::DELETE, format!("{foreign_prefix}/revert"), None).await.unwrap();
        assert_eq!(foreign_redo.status(), Status::FORBIDDEN, "{label} foreign delete revert");
        let foreign_inbox_list = send(Method::GET, format!("{foreign_prefix}/inbox"), None).await.unwrap();
        assert_eq!(foreign_inbox_list.status(), Status::FORBIDDEN, "{label} foreign inbox list");
        let foreign_inbox_patch =
            send(Method::PATCH, format!("{foreign_prefix}/inbox/inb_1"), Some(json!({"delivery": "steer"})))
                .await
                .unwrap();
        assert_eq!(foreign_inbox_patch.status(), Status::FORBIDDEN, "{label} foreign inbox patch");
        let foreign_inbox_cancel = send(Method::DELETE, format!("{foreign_prefix}/inbox/inb_1"), None).await.unwrap();
        assert_eq!(foreign_inbox_cancel.status(), Status::FORBIDDEN, "{label} foreign inbox cancel");
        let unallowlisted =
            send(Method::POST, format!("{base}/workspaces/{ws_id}/instance/api/not-allowed"), Some(json!({})))
                .await
                .unwrap();
        assert_eq!(unallowlisted.status(), Status::FORBIDDEN, "{label} unallowlisted native route");
        let host_admin = send(Method::POST, format!("{base}/api/remote-control/start"), Some(json!({}))).await.unwrap();
        assert_eq!(host_admin.status(), Status::NOT_FOUND, "{label} host-only route");
    }

    // Unpaired client is refused with 401 on admitted session control routes.
    let unpaired = client
        .post(format!("{prefix}/permission/per_1/reply"))
        .header(header::HOST, host)
        .header(header::ORIGIN, &origin)
        .json(&json!({"decision": "once"}))
        .send()
        .await
        .unwrap();
    assert_eq!(unpaired.status(), Status::UNAUTHORIZED);
    let unpaired_goal = client
        .get(format!("{base}/api/workspaces/{ws_id}/sessions/ses_owned/goal"))
        .header(header::HOST, host)
        .send()
        .await
        .unwrap();
    assert_eq!(unpaired_goal.status(), Status::UNAUTHORIZED);
    let moved = client
        .get(format!("{base}/api/workspaces/{ws_id}/sessions/ses_goal_moved/goal"))
        .header(header::HOST, host)
        .header(header::COOKIE, &browser_cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(moved.json::<Value>().await.unwrap(), json!({"status":"unavailable"}));

    server_task.abort();
    native_task.abort();
}
