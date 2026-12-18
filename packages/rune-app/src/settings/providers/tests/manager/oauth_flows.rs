use super::*;

#[test]
fn oauth_auto_polling_opens_url_completes_and_cancel_sends_delete() {
    platform::block_on(async {
        let http = Http::new().await;
        let integrations = json!([
            {
                "id": "openai",
                "name": "OpenAI",
                "methods": [
                    { "id": "codex", "type": "oauth", "label": "ChatGPT" }
                ],
                "connections": []
            }
        ]);

        let mut rt = make_rt(http.backend.clone());
        assert!(tick(&mut rt, 10.0));
        reply_catalog(&http, integrations.clone(), json!([]), json!([]), None).await;
        poll_until(&mut rt, 10.0, |h| h.catalog.manager.snapshot.is_some());

        // Start OAuth auto flow.
        click(&mut rt, "providers-connect-button", 10.0);
        click(&mut rt, "provider-auth-continue", 10.0);
        assert!(tick(&mut rt, 10.0));
        let post = http.accept().await;
        assert!(
            post.header
                .starts_with("POST /workspaces/ws1/instance/api/integration/openai/connect/oauth?"),
            "{}",
            post.header
        );
        assert_eq!(post.body["methodID"], "codex");
        post.reply(
            200,
            json!({
                "location": { "directory": "/repo/a" },
                "data": {
                    "attemptID": "att_1",
                    "url": "https://auth.example.test/start",
                    "instructions": "Finish in browser",
                    "mode": "auto"
                }
            }),
        )
        .await;

        // First poll opens external URL via Tx and immediately issues first status GET.
        poll_until(&mut rt, 10.0, |h| {
            h.catalog
                .manager
                .connect
                .as_ref()
                .is_some_and(|f| f.stage == manager::AuthStage::Waiting)
        });
        assert_eq!(rt.take_url_requests(), ["https://auth.example.test/start"]);

        let st1 = http.accept().await;
        assert!(
            st1.header.starts_with(
                "GET /workspaces/ws1/instance/api/integration/openai/connect/oauth/att_1?"
            ),
            "{}",
            st1.header
        );
        st1.reply(
            200,
            json!({ "location": { "directory": "/repo/a" }, "data": { "status": "pending" } }),
        )
        .await;
        poll_until(&mut rt, 10.0, |h| !h.catalog.manager.poll_flight_active());

        // Cancel sends DELETE and returns to Prompts.
        click(&mut rt, "provider-auth-cancel-wait", 10.5);
        let del = http.accept().await;
        assert!(
            del.header.starts_with(
                "DELETE /workspaces/ws1/instance/api/integration/openai/connect/oauth/att_1?"
            ),
            "{}",
            del.header
        );
        del.reply(204, json!({})).await;
        assert_eq!(
            rt.state.catalog.manager.connect.as_ref().unwrap().stage,
            manager::AuthStage::Prompts
        );

        // Now test OAuth code flow.
        click(&mut rt, "provider-auth-continue", 11.0);
        assert!(tick(&mut rt, 11.0));
        let post2 = http.accept().await;
        post2
            .reply(
                200,
                json!({
                    "location": { "directory": "/repo/a" },
                    "data": {
                        "attemptID": "att_2",
                        "url": "https://auth.example.test/code",
                        "instructions": "Paste code",
                        "mode": "code"
                    }
                }),
            )
            .await;
        poll_until(&mut rt, 11.0, |h| {
            h.catalog
                .manager
                .connect
                .as_ref()
                .is_some_and(|f| f.stage == manager::AuthStage::Code)
        });
        assert_eq!(rt.take_url_requests(), ["https://auth.example.test/code"]);

        rt.update(|h, _| {
            h.catalog.manager.connect.as_mut().unwrap().oauth_code =
                rune::TextEdit::new("CODE-999");
        });
        rt.frame(11.0);
        click(&mut rt, "provider-auth-submit-code", 11.0);
        assert!(tick(&mut rt, 11.0));
        let complete = http.accept().await;
        assert!(
            complete.header.starts_with(
                "POST /workspaces/ws1/instance/api/integration/openai/connect/oauth/att_2/complete?"
            ),
            "{}",
            complete.header
        );
        assert_eq!(complete.body["code"], "CODE-999");
        complete.reply(200, json!({})).await;
        poll_until(&mut rt, 11.0, |h| h.catalog.manager.connect.is_none());
    });
}

#[test]
fn closing_modal_mid_oauth_post_aborts_socket_and_logical_clock_advances_polling() {
    platform::block_on(async {
        let http = Http::new().await;
        let integrations = json!([
            {
                "id": "openai",
                "name": "OpenAI",
                "methods": [
                    { "id": "codex", "type": "oauth", "label": "ChatGPT" }
                ],
                "connections": []
            }
        ]);

        let mut rt = make_rt(http.backend.clone());
        assert!(tick(&mut rt, 1.0));
        reply_catalog(&http, integrations.clone(), json!([]), json!([]), None).await;
        poll_until(&mut rt, 1.0, |h| h.catalog.manager.snapshot.is_some());

        // Start OAuth POST, then close the modal BEFORE the POST returns -> HTTP socket aborts immediately.
        click(&mut rt, "providers-connect-button", 1.0);
        click(&mut rt, "provider-auth-continue", 1.0);
        assert!(tick(&mut rt, 1.0));
        let post = http.accept().await;
        assert!(
            post.header
                .starts_with("POST /workspaces/ws1/instance/api/integration/openai/connect/oauth?"),
            "{}",
            post.header
        );
        click(&mut rt, "provider-auth-close", 1.0);
        assert!(rt.state.catalog.manager.connect.is_none());
        post.disconnected().await;

        // Second flow: verify logical-clock polling advances from pending -> second poll at now+1.0 -> completed.
        click(&mut rt, "providers-connect-button", 10.0);
        click(&mut rt, "provider-auth-continue", 10.0);
        assert!(tick(&mut rt, 10.0));
        let post2 = http.accept().await;
        post2
            .reply(
                200,
                json!({
                    "location": { "directory": "/repo/a" },
                    "data": {
                        "attemptID": "att_poll",
                        "url": "https://auth.example.test/poll",
                        "instructions": "Wait",
                        "mode": "auto"
                    }
                }),
            )
            .await;
        poll_until(&mut rt, 10.0, |h| {
            h.catalog
                .manager
                .connect
                .as_ref()
                .is_some_and(|f| f.stage == manager::AuthStage::Waiting)
        });
        let st1 = http.accept().await;
        st1.reply(
            200,
            json!({ "location": { "directory": "/repo/a" }, "data": { "status": "pending" } }),
        )
        .await;
        poll_until(&mut rt, 10.0, |h| !h.catalog.manager.poll_flight_active());

        // Before 11.0, no second poll is sent.
        assert!(!tick(&mut rt, 10.5));
        http.quiet().await;

        // At 11.0 (logical clock + 1.0s), second poll fires and settles as completed.
        assert!(tick(&mut rt, 11.0));
        let st2 = http.accept().await;
        assert!(
            st2.header.starts_with(
                "GET /workspaces/ws1/instance/api/integration/openai/connect/oauth/att_poll?"
            ),
            "{}",
            st2.header
        );
        st2.reply(
            200,
            json!({ "location": { "directory": "/repo/a" }, "data": { "status": "complete" } }),
        )
        .await;
        poll_until(&mut rt, 11.0, |h| h.catalog.manager.connect.is_none());
    });
}
