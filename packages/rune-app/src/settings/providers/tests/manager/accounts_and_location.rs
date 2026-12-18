use super::*;

#[test]
fn accounts_rename_survives_refresh_and_failure_and_501_degrades_gracefully() {
    platform::block_on(async {
        let http = Http::new().await;
        let integrations = json!([
            {
                "id": "openai",
                "name": "OpenAI",
                "methods": [{ "type": "key", "label": "API key" }],
                "connections": [
                    { "type": "credential", "id": "cred_1", "label": "default", "method": "oauth" },
                    { "type": "credential", "id": "cred_2", "label": "Work", "method": "key" }
                ]
            }
        ]);
        let providers = json!([{ "id": "openai", "integrationID": "openai", "name": "OpenAI" }]);
        let selection = json!({
            "supported": true,
            "enabled": false,
            "logins": { "cred_1": "alice@example.test" }
        });

        let mut rt = make_rt(http.backend.clone());
        assert!(tick(&mut rt, 1.0));
        reply_catalog(
            &http,
            integrations.clone(),
            providers.clone(),
            json!([]),
            Some(("openai", selection.clone())),
        )
        .await;
        poll_until(&mut rt, 1.0, |h| h.catalog.manager.snapshot.is_some());

        // Sanitized login email is displayed for default credential.
        let tree_text = rt.accessibility_json().to_string();
        assert!(tree_text.contains("alice@example.test"), "{tree_text}");

        // Open Rename, type draft, trigger refresh -> draft MUST survive refresh!
        click(&mut rt, "provider-account-rename-openai", 1.0);
        rt.update(|h, _| {
            *h.catalog.manager.rename_text_mut("openai", "cred_1") =
                rune::TextEdit::new("Personal");
        });
        rt.frame(1.0);
        rt.update(|h, _| h.catalog.manager.request_refresh());
        assert!(tick(&mut rt, 1.0));
        reply_catalog(
            &http,
            integrations.clone(),
            providers.clone(),
            json!([]),
            Some(("openai", selection.clone())),
        )
        .await;
        poll_until(&mut rt, 1.0, |h| !h.catalog.manager.catalog_flight_active());
        assert_eq!(
            rt.state
                .catalog
                .manager
                .rename_draft("openai", "cred_1")
                .unwrap()
                .text
                .text,
            "Personal"
        );

        // Submit Rename against a 501 Not Implemented (server-rs fallback) -> degrades cleanly & keeps draft!
        click(&mut rt, "provider-account-rename-save-openai", 1.0);
        assert!(tick(&mut rt, 1.0));
        let patch = http.accept().await;
        assert!(
            patch
                .header
                .starts_with("PATCH /workspaces/ws1/instance/api/credential/cred_1 "),
            "{}",
            patch.header
        );
        assert!(
            patch
                .header
                .to_ascii_lowercase()
                .contains("x-codenomad-location:"),
            "{}",
            patch.header
        );
        assert_eq!(patch.body["label"], "Personal");
        patch
            .reply(501, json!({ "error": "Not implemented" }))
            .await;

        poll_until(&mut rt, 1.0, |h| {
            h.catalog.manager.account_errors.contains_key("openai")
        });
        assert_eq!(
            rt.state.catalog.manager.account_errors["openai"].as_str(),
            t("integrations.connection.unsupported")
        );
        assert_eq!(
            rt.state
                .catalog
                .manager
                .rename_draft("openai", "cred_1")
                .unwrap()
                .text
                .text,
            "Personal"
        );
        reply_catalog(
            &http,
            integrations.clone(),
            providers.clone(),
            json!([]),
            Some(("openai", selection.clone())),
        )
        .await;
        poll_until(&mut rt, 1.0, |h| !h.catalog.manager.catalog_flight_active());

        // Toggle Auto-select -> PUT /api/workspaces/ws1/provider-accounts/openai.
        click(&mut rt, "provider-account-auto-openai", 2.0);
        assert!(tick(&mut rt, 2.0));
        let put = http.accept().await;
        assert!(
            put.header
                .starts_with("PUT /api/workspaces/ws1/provider-accounts/openai "),
            "{}",
            put.header
        );
        assert_eq!(put.body["directory"], "/repo/a");
        assert_eq!(put.body["enabled"], true);
        put.reply(
            200,
            json!({ "supported": true, "enabled": true, "logins": { "cred_1": "alice@example.test" } }),
        )
        .await;
        poll_until(&mut rt, 2.0, |h| {
            h.catalog.manager.snapshot.as_ref().unwrap().providers[0]
                .account_selection
                .enabled
        });
        reply_catalog(
            &http,
            integrations.clone(),
            providers.clone(),
            json!([]),
            Some((
                "openai",
                json!({ "supported": true, "enabled": true, "logins": { "cred_1": "alice@example.test" } }),
            )),
        )
        .await;
        poll_until(&mut rt, 2.0, |h| {
            !h.catalog.manager.catalog_flight_active() && !h.catalog.manager.any_account_busy()
        });

        // Remove active credential -> DELETE /workspaces/ws1/instance/api/credential/cred_1.
        click(&mut rt, "provider-account-remove-openai", 3.0);
        assert!(tick(&mut rt, 3.0));
        let del = http.accept().await;
        assert!(
            del.header
                .starts_with("DELETE /workspaces/ws1/instance/api/credential/cred_1 "),
            "{}",
            del.header
        );
        assert!(
            del.header
                .to_ascii_lowercase()
                .contains("x-codenomad-location:"),
            "{}",
            del.header
        );
        del.reply(200, json!({})).await;
    });
}

#[test]
fn session_move_cancels_stale_location_and_duplicate_labels_and_live_form_visibility_work() {
    platform::block_on(async {
        let http = Http::new().await;
        let integrations = json!([
            {
                "id": "custom",
                "name": "Custom",
                "methods": [{
                    "type": "key",
                    "label": "API key",
                    "form": [
                        { "key": "tier", "type": "string", "title": "Tier", "required": true },
                        {
                            "key": "endpoint",
                            "type": "string",
                            "title": "Enterprise Endpoint",
                            "required": true,
                            "when": [{ "key": "tier", "op": "eq", "value": "enterprise" }]
                        }
                    ]
                }],
                "connections": []
            },
            {
                "id": "openai",
                "name": "OpenAI",
                "methods": [{ "type": "key", "label": "API key" }],
                "connections": [
                    { "type": "credential", "id": "cred_1", "label": "Work", "method": "key" },
                    { "type": "credential", "id": "cred_2", "label": "Work", "method": "key" },
                    { "type": "credential", "id": "cred_3", "label": "Work (2)", "method": "key" }
                ]
            }
        ]);
        let providers = json!([{ "id": "openai", "integrationID": "openai", "name": "OpenAI" }]);
        let selection = json!({ "supported": false, "enabled": false, "logins": {} });

        let mut rt = make_rt(http.backend.clone());
        assert!(tick(&mut rt, 1.0));
        reply_catalog(
            &http,
            integrations.clone(),
            providers.clone(),
            json!([]),
            Some(("openai", selection.clone())),
        )
        .await;
        poll_until(&mut rt, 1.0, |h| h.catalog.manager.snapshot.is_some());

        // Dynamic form: typing "enterprise" into `tier` immediately reveals `endpoint` in modal view.
        click(&mut rt, "providers-connect-button", 1.0);
        assert!(node(&rt.accessibility_json(), "provider-form-text-endpoint").is_none());
        rt.update(|h, _| {
            *h.catalog.manager.form_text_edit_mut("tier") = rune::TextEdit::new("enterprise");
        });
        rt.frame(1.0);
        assert!(node(&rt.accessibility_json(), "provider-form-text-endpoint").is_some());
        assert!(!rt.state.catalog.manager.can_submit_auth());

        // Session move bumps target authority, cancels the stale modal, and reloads the moved directory.
        rt.update(|h, _| {
            assert!(h.target.session_moved("ws1", "ses1"));
        });
        assert!(tick(&mut rt, 2.0));
        assert!(rt.state.catalog.manager.connect.is_none());
        let dir2 = "/repo/moved";
        let session = http.accept().await;
        session
            .reply(
                200,
                json!({ "data": { "id": "ses1", "location": { "directory": dir2 } } }),
            )
            .await;
        for _ in 0..4 {
            let req = http.accept().await;
            let path = req.header.split_whitespace().nth(1).unwrap();
            let data = if path.contains("/websearch/provider?") {
                json!([])
            } else if path.contains("/integration?") {
                integrations.clone()
            } else if path.contains("/provider?") {
                providers.clone()
            } else {
                json!([])
            };
            req.reply(
                200,
                json!({ "location": { "directory": dir2 }, "data": data }),
            )
            .await;
        }
        let meta = http.accept().await;
        meta.reply(200, json!({ "capabilities": ["integrations"] }))
            .await;
        let acc = http.accept().await;
        acc.reply(200, selection).await;
        poll_until(&mut rt, 2.0, |h| {
            h.catalog
                .manager
                .snapshot
                .as_ref()
                .is_some_and(|s| s.directory == dir2)
        });

        // Duplicate display labels ("Work", "Work", "Work (2)"): choosing index 2 activates cred_3, not cred_2!
        click(&mut rt, "provider-account-select-openai-trigger", 2.0);
        let options: Vec<(f32, f32)> = rt
            .elements()
            .iter()
            .filter(|e| e.role == "option")
            .map(|e| (e.rect[0] + e.rect[2] * 0.5, e.rect[1] + e.rect[3] * 0.5))
            .collect();
        assert_eq!(options.len(), 3);
        let (x, y) = options[2];
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(2.0);
        assert!(tick(&mut rt, 2.0));
        let act = http.accept().await;
        assert!(
            act.header
                .starts_with("POST /workspaces/ws1/instance/api/credential/cred_3/activate "),
            "{}",
            act.header
        );
        assert!(
            act.header
                .to_ascii_lowercase()
                .contains("x-codenomad-location:"),
            "{}",
            act.header
        );
        act.reply(200, json!({})).await;
    });
}

#[test]
fn coalesced_location_invalidation_cancels_connect_modal_without_authority_change() {
    platform::block_on(async {
        let http = Http::new().await;
        let integrations = json!([{
            "id": "custom",
            "name": "Custom",
            "methods": [{ "type": "key", "label": "API key" }],
            "connections": []
        }]);
        let mut rt = make_rt(http.backend.clone());
        assert!(tick(&mut rt, 1.0));
        reply_catalog(&http, integrations, json!([]), json!([]), None).await;
        poll_until(&mut rt, 1.0, |h| h.catalog.manager.snapshot.is_some());

        click(&mut rt, "providers-connect-button", 1.0);
        assert!(rt.state.catalog.manager.connect.is_some());
        let auth_before = rt.state.target.provider_authority();
        rt.update(|h, _| {
            h.target.invalidate_location();
        });
        assert_eq!(rt.state.target.provider_authority(), auth_before);
        assert!(tick(&mut rt, 2.0));
        assert!(rt.state.catalog.manager.connect.is_none());
    });
}
