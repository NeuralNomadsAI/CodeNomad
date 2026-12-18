use super::*;

fn images_panel(digest: &str) -> Value {
    json!({
        "version": 1,
        "records": [{
            "manifest": {
                "id": "fixture.images", "name": "Fixture Images", "version": "1.0.0", "apiVersion": 1,
                "author": "Fixture", "license": "MIT", "repository": "https://github.com/fixture/images",
                "permissions": ["session.context", "images.conversation", "composer.prefill"]
            },
            "files": {"init.js": "module.exports = {};"},
            "digest": digest,
            "enabled": true
        }]
    })
}

#[tokio::test]
async fn images_lookup_dispatches_to_standalone_plugin_without_backend_lease() {
    let mut h = Harness::new(true).await;
    h._readiness = None;
    let digest = rev('a');
    fs::write(h.app.data.join("panel-scripts.json"), images_panel(&digest).to_string()).unwrap();
    h.mock.lock().unwrap().rpc_output = Some(json!({"status":"absent"}));

    let response = h
        .client
        .post(format!("{}/api/panel-scripts/fixture.images/call", h.base))
        .json(&json!({"instanceId": h.workspace_id, "digest": digest, "method": "conversation.status"}))
        .send()
        .await
        .unwrap();
    let status = response.status();
    let body: Value = response.json().await.unwrap();
    assert_eq!(status, Status::OK, "{body}");
    assert_eq!(body["lookup"], "absent");
    let mock = h.mock.lock().unwrap();
    assert_eq!(mock.plugin_polls, 0);
    assert_eq!(mock.calls.len(), 1);
    assert_eq!(mock.calls[0].method, "imagesConversation");
    assert_eq!(mock.calls[0].input, json!({"mode":"lookup"}));
}

#[tokio::test]
async fn images_lookup_succeeds_on_first_dispatch_with_a_missing_lease_file() {
    let h = Harness::new(true).await;
    let digest = rev('a');
    fs::write(h.app.data.join("panel-scripts.json"), images_panel(&digest).to_string()).unwrap();
    h.follower_enabled.store(false, Relaxed);
    fs::remove_file(&h.lease_path).unwrap();
    h.mock.lock().unwrap().rpc_output = Some(json!({"status":"absent"}));

    let response = h
        .client
        .post(format!("{}/api/panel-scripts/fixture.images/call", h.base))
        .json(&json!({"instanceId": h.workspace_id, "digest": digest, "method": "conversation.status"}))
        .send()
        .await
        .unwrap();
    let status = response.status();
    let body: Value = response.json().await.unwrap();
    assert_eq!(status, Status::OK, "{body}");
    assert_eq!(body["lookup"], "absent");
    let mock = h.mock.lock().unwrap();
    assert_eq!(mock.plugin_polls, 0);
    assert_eq!(mock.calls.len(), 1);
}

#[tokio::test]
async fn only_images_lookup_retries_after_cold_location_readiness() {
    let h = Harness::new(true).await;
    let digest = rev('a');
    let store = h.app.data.join("panel-scripts.json");
    let mut panel = images_panel(&digest);
    fs::write(&store, panel.to_string()).unwrap();
    {
        let mut mock = h.mock.lock().unwrap();
        mock.rpc_output = Some(json!({"status": "absent"}));
        mock.cold_images_acks = Some(h.readiness_acks.clone());
    }

    let call = |method, session, input| {
        h.client.post(format!("{}/api/panel-scripts/fixture.images/call", h.base)).json(&json!({
            "instanceId": h.workspace_id, "digest": digest, "method": method, "sessionID": session, "input": input
        }))
    };
    // The fixture has a workspace record but no Location-scoped calls before lookup.
    let response = call("conversation.status", None, Value::Null).send().await.unwrap();
    let status = response.status();
    let body: Value = response.json().await.unwrap();
    assert_eq!(status, Status::OK, "{body}");
    assert_eq!(body["lookup"], "absent");
    {
        let mut mock = h.mock.lock().unwrap();
        assert_eq!(mock.plugin_polls, 1);
        assert_eq!(h.readiness_acks.load(Relaxed), 1);
        assert_eq!(mock.calls.len(), 2);
        for call in &mock.calls {
            assert_eq!(call.method, "imagesConversation");
            assert_eq!(call.directory, h.workspace_dir.to_string_lossy());
            assert_eq!(call.input, json!({"mode": "lookup"}));
        }
        mock.rpc_output = Some(json!({"status":"path", "path":"reference.png"}));
    }

    let targets = vec![json!({"messageID":"msg_image", "part":0}); 16];
    let result: Value = call("composer.references", Some("ses_image"), json!(targets))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(result["paths"], json!(vec!["reference.png"; 16]));
    for method in ["conversation.open", "conversation.startNew"] {
        assert_eq!(call(method, None, Value::Null).send().await.unwrap().status(), Status::OK);
    }
    {
        let mut mock = h.mock.lock().unwrap();
        assert_eq!(mock.plugin_polls, 1);
        assert_eq!(h.readiness_acks.load(Relaxed), 1);
        assert_eq!(mock.calls.len(), 20);
        mock.calls.clear();
        mock.plugin_polls = 0;
        mock.rpc_status = Status::BAD_REQUEST;
        panel["records"][0]["enabled"] = json!(false);
        mock.on_session_get = Some(Box::new(move || fs::write(store, panel.to_string()).unwrap()));
    }

    let response = call("conversation.status", Some("ses_image"), Value::Null).send().await.unwrap();
    assert_eq!(response.status(), Status::SERVICE_UNAVAILABLE);
    assert_eq!(response.json::<Value>().await.unwrap(), json!({"error":"panel-extension-unavailable"}));
    let mock = h.mock.lock().unwrap();
    assert_eq!(mock.plugin_polls, 0);
    assert_eq!(mock.calls.len(), 1);
}

#[tokio::test]
async fn images_lookup_retry_respects_placement_and_grant() {
    #[derive(Debug)]
    enum Change {
        MoveBeforeReadiness,
        MoveDuringReadiness,
        RevokeGrant,
    }

    for change in [Change::MoveBeforeReadiness, Change::MoveDuringReadiness, Change::RevokeGrant] {
        let h = Harness::new(true).await;
        let digest = rev('a');
        let store = h.app.data.join("panel-scripts.json");
        let mut panel = images_panel(&digest);
        fs::write(&store, panel.to_string()).unwrap();
        {
            let mut mock = h.mock.lock().unwrap();
            mock.rpc_output = Some(json!({"status":"absent"}));
            mock.cold_images_acks = Some(h.readiness_acks.clone());
            let moved = h.dir.0.join("moved").to_string_lossy().into_owned();
            match change {
                Change::MoveBeforeReadiness => mock.move_on_get = Some((2, moved)),
                Change::MoveDuringReadiness => {
                    mock.on_plugin_poll = Some(Box::new(move |mock| mock.session_dir = moved))
                }
                Change::RevokeGrant => {
                    panel["records"][0]["enabled"] = json!(false);
                    mock.on_plugin_poll = Some(Box::new(move |_| fs::write(store, panel.to_string()).unwrap()));
                }
            }
        }
        let response = h
            .client
            .post(format!("{}/api/panel-scripts/fixture.images/call", h.base))
            .json(&json!({
                "instanceId": h.workspace_id, "digest": digest, "method": "conversation.status", "sessionID": "ses_image"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), Status::SERVICE_UNAVAILABLE, "{change:?}");
        assert_eq!(response.json::<Value>().await.unwrap(), json!({"error":"panel-extension-unavailable"}));
        let mock = h.mock.lock().unwrap();
        let readiness = usize::from(!matches!(change, Change::MoveBeforeReadiness));
        assert_eq!(mock.plugin_polls, readiness, "{change:?}");
        assert_eq!(h.readiness_acks.load(Relaxed), readiness, "{change:?}");
        assert_eq!(mock.calls.len(), 1, "{change:?}");
    }
}

#[tokio::test]
async fn images_lookup_skips_retry_when_error_body_stalls_or_lease_is_absent() {
    for stall_error_body in [true, false] {
        let mut h = Harness::new(true).await;
        if !stall_error_body {
            h._readiness = None;
        }
        let digest = rev('a');
        fs::write(h.app.data.join("panel-scripts.json"), images_panel(&digest).to_string()).unwrap();
        {
            let mut mock = h.mock.lock().unwrap();
            mock.rpc_status = Status::BAD_REQUEST;
            mock.stall_rpc_error_body = stall_error_body;
            mock.cold_images_acks = Some(h.readiness_acks.clone());
        }
        let response = h
            .client
            .post(format!("{}/api/panel-scripts/fixture.images/call", h.base))
            .json(&json!({
                "instanceId": h.workspace_id, "digest": digest, "method": "conversation.status", "sessionID": "ses_image"
            }))
            .timeout(Duration::from_secs(3))
            .send()
            .await
            .expect("lookup must not wait for a stalled error body");
        assert_eq!(response.status(), Status::SERVICE_UNAVAILABLE);
        assert_eq!(response.json::<Value>().await.unwrap(), json!({"error":"panel-extension-unavailable"}));
        let mock = h.mock.lock().unwrap();
        assert_eq!(mock.session_gets, 1);
        assert_eq!(mock.plugin_polls, 0);
        assert_eq!(mock.calls.len(), 1);
    }
}

#[tokio::test]
async fn images_conversation_open_and_new_confirm_supervised_root_ownership() {
    let h = Harness::new(true).await;
    fs::write(&h.app.settings.location.config, "ui:\n  settings:\n    newConversationPermissions: supervised\n")
        .unwrap();
    let ws = h.app.workspace(&h.workspace_id).unwrap();
    let ep = h.app.native.endpoint().unwrap();

    // 1. Creating a new Images conversation under Supervised default records private ownership
    //    so GET /permission-mode reports Supervised instead of Autonomous.
    h.mock.lock().unwrap().rpc_output =
        Some(json!({ "status": "found", "sessionID": "ses_design_new", "created": true }));
    let created = super::super::panel_method(
        &h.app,
        &ws,
        &ep,
        None,
        "imagesConversation",
        &json!({ "mode": "new", "title": "Design" }),
        64 * 1024,
        Duration::from_secs(5),
    )
    .await
    .unwrap();
    assert_eq!(created["created"], true);
    assert_eq!(created["sessionID"], "ses_design_new");
    {
        let g = h.mock.lock().unwrap();
        assert_eq!(g.calls.len(), 1);
        assert!(g.calls[0].input["permissions"].is_array());
    }
    let blocks = h.app.settings.private_state_owner("sessionPermissionBlocks").unwrap();
    assert_eq!(blocks.len(), 1, "created Supervised Images root must record ownership");
    let (_, stored) = blocks.iter().next().unwrap();
    assert_eq!(stored["target"]["id"], "ses_design_new");

    let mode_res = h.client.get(h.url("/sessions/ses_design_new/permission-mode")).send().await.unwrap();
    assert_eq!(mode_res.status(), Status::OK);
    assert_eq!(mode_res.json::<Value>().await.unwrap(), json!({ "mode": "supervised" }));

    // 2. Reopening an existing Images conversation (created: false) does not call confirm_root
    //    or fail when the existing session has Autonomous permissions.
    {
        let mut g = h.mock.lock().unwrap();
        g.session_permissions = json!([]);
        g.rpc_output = Some(json!({ "status": "found", "sessionID": "ses_design_existing", "created": false }));
    }
    let opened = super::super::panel_method(
        &h.app,
        &ws,
        &ep,
        None,
        "imagesConversation",
        &json!({ "mode": "open", "title": "Design" }),
        64 * 1024,
        Duration::from_secs(5),
    )
    .await
    .unwrap();
    assert_eq!(opened["created"], false);
    assert_eq!(opened["sessionID"], "ses_design_existing");
    assert_eq!(
        h.app.settings.private_state_owner("sessionPermissionBlocks").unwrap().len(),
        1,
        "reopening an existing conversation must not add a new ownership record"
    );
}
