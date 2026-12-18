use super::*;
use rune::{Key, KeyEvent, Mods};

#[test]
fn api_key_connect_modal_traps_focus_restores_on_escape_and_wipes_secret() {
    platform::block_on(async {
        let http = Http::new().await;
        let integrations = json!([
            {
                "id": "anthropic",
                "name": "Anthropic",
                "methods": [{ "type": "key", "label": "API key" }],
                "connections": []
            },
            {
                "id": "openai",
                "name": "OpenAI",
                "methods": [{ "type": "key", "label": "API key" }],
                "connections": [{ "type": "credential", "id": "cred_1", "label": "Primary", "method": "key" }]
            }
        ]);
        let providers = json!([{ "id": "openai", "integrationID": "openai", "name": "OpenAI" }]);
        let models = json!([{ "id": "gpt-5", "providerID": "openai" }]);

        let mut rt = make_rt(http.backend.clone());
        assert!(tick(&mut rt, 1.0));
        reply_catalog(
            &http,
            integrations.clone(),
            providers.clone(),
            models.clone(),
            None,
        )
        .await;
        poll_until(&mut rt, 1.0, |h| h.catalog.manager.snapshot.is_some());

        // Focus Connect button and open modal via click.
        rt.update(|_, tx| tx.focus("providers-connect-button", true));
        rt.frame(1.0);
        click(&mut rt, "providers-connect-button", 1.0);
        rt.frame(1.0);
        let tree = rt.accessibility_json();
        let dialog = node(&tree, "provider-auth-dialog").expect("connect modal");
        assert_eq!(dialog["role"], "dialog");
        assert!(is_focused(&rt, "provider-auth-close"));

        // Tab stays trapped inside the modal (never reaches providers-search outside).
        for _ in 0..4 {
            rt.key(KeyEvent {
                key: Key::Tab,
                mods: Mods::default(),
            });
            rt.frame(1.0);
            let cur_tree = rt.accessibility_json();
            let cur_dialog = node(&cur_tree, "provider-auth-dialog").expect("modal still open");
            assert!(has_focused_descendant(cur_dialog));
            assert!(!is_focused(&rt, "providers-search"));
        }

        // Escape closes modal and restores focus to Connect button.
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1.0);
        rt.frame(1.0);
        assert!(node(&rt.accessibility_json(), "provider-auth-dialog").is_none());
        assert!(is_focused(&rt, "providers-connect-button"));

        // Reopen, fill API key, submit -> POST connect/key, closes modal, wipes secret, refreshes.
        click(&mut rt, "providers-connect-button", 1.0);
        rt.update(|h, _| {
            h.catalog.manager.connect.as_mut().unwrap().api_key =
                rune::TextEdit::new("sk-ant-secret-123");
        });
        rt.frame(1.0);
        click(&mut rt, "provider-auth-continue", 1.0);
        assert!(tick(&mut rt, 1.0));

        let post = http.accept().await;
        assert!(
            post.header.starts_with(
                "POST /workspaces/ws1/instance/api/integration/anthropic/connect/key?location%5Bdirectory%5D=%2Frepo%2Fa "
            ),
            "{}",
            post.header
        );
        assert_eq!(post.body["key"], "sk-ant-secret-123");
        post.reply(204, json!({})).await;

        poll_until(&mut rt, 1.0, |h| h.catalog.manager.connect.is_none());
        let next_integrations = json!([
            {
                "id": "anthropic",
                "name": "Anthropic",
                "methods": [{ "type": "key", "label": "API key" }],
                "connections": [{ "type": "credential", "id": "cred_a", "label": "default", "method": "key" }]
            }
        ]);
        reply_catalog(
            &http,
            next_integrations,
            json!([{ "id": "anthropic", "integrationID": "anthropic", "name": "Anthropic" }]),
            json!([]),
            Some((
                "anthropic",
                json!({ "supported": false, "enabled": false, "logins": {} }),
            )),
        )
        .await;
        poll_until(&mut rt, 1.0, |h| {
            h.catalog.manager.snapshot.as_ref().is_some_and(|s| {
                s.providers
                    .iter()
                    .any(|p| p.id == "anthropic" && p.is_configured())
            })
        });
    });
}

#[test]
fn command_external_snapshotted_methods_and_absent_optional_fields() {
    platform::block_on(async {
        let http = Http::new().await;
        let integrations = json!([
            {
                "id": "acme",
                "name": "Acme",
                "methods": [
                    { "id": "cli", "type": "command", "label": "CLI", "command": ["acme", "login"] },
                    {
                        "id": "ext",
                        "type": "external",
                        "label": "External",
                        "form": [
                            { "key": "optional_note", "type": "string", "title": "Note" },
                            { "key": "custom_tags", "type": "multiselect", "title": "Tags", "custom": true, "options": [] }
                        ]
                    }
                ],
                "connections": []
            }
        ]);

        let mut rt = make_rt(http.backend.clone());
        assert!(tick(&mut rt, 1.0));
        reply_catalog(&http, integrations.clone(), json!([]), json!([]), None).await;
        poll_until(&mut rt, 1.0, |h| h.catalog.manager.snapshot.is_some());

        // Start command connect flow -> pending status message -> complete.
        click(&mut rt, "providers-connect-button", 1.0);
        click(&mut rt, "provider-auth-continue", 1.0);
        assert!(tick(&mut rt, 1.0));
        let post = http.accept().await;
        assert!(
            post.header
                .starts_with("POST /workspaces/ws1/instance/api/integration/acme/connect/command?"),
            "{}",
            post.header
        );
        assert_eq!(post.body["methodID"], "cli");
        post.reply(
            200,
            json!({ "location": { "directory": "/repo/a" }, "data": { "attemptID": "cmd_1" } }),
        )
        .await;
        poll_until(&mut rt, 1.0, |h| {
            h.catalog
                .manager
                .connect
                .as_ref()
                .is_some_and(|f| f.stage == manager::AuthStage::Waiting)
        });
        let st1 = http.accept().await;
        st1.reply(
            200,
            json!({ "location": { "directory": "/repo/a" }, "data": { "status": "pending", "message": "Waiting for CLI" } }),
        )
        .await;
        poll_until(&mut rt, 1.0, |h| !h.catalog.manager.poll_flight_active());
        assert!(
            rt.accessibility_json()
                .to_string()
                .contains("Waiting for CLI")
        );

        assert!(tick(&mut rt, 2.0));
        let st2 = http.accept().await;
        st2.reply(
            200,
            json!({ "location": { "directory": "/repo/a" }, "data": { "status": "complete" } }),
        )
        .await;
        poll_until(&mut rt, 2.0, |h| h.catalog.manager.connect.is_none());
        reply_catalog(&http, integrations.clone(), json!([]), json!([]), None).await;
        poll_until(&mut rt, 2.0, |h| !h.catalog.manager.catalog_flight_active());

        // Open modal, select External (index 1), then mutate snapshot to reorder methods:
        // ConnectFlow keeps snapshotted methods and omits untouched optional fields from answer.
        click(&mut rt, "providers-connect-button", 3.0);
        rt.update(|h, _| h.catalog.manager.select_method(1));
        rt.update(|h, _| {
            if let Some(snap) = &mut h.catalog.manager.snapshot
                && let Some(prov) = snap.providers.first_mut()
            {
                prov.methods.reverse();
            }
        });
        rt.frame(3.0);
        click(&mut rt, "provider-auth-continue", 3.0);
        assert!(tick(&mut rt, 3.0));
        let ext = http.accept().await;
        assert!(
            ext.header.starts_with(
                "POST /workspaces/ws1/instance/api/integration/acme/connect/external?"
            ),
            "{}",
            ext.header
        );
        assert_eq!(ext.body["methodID"], "ext");
        assert_eq!(ext.body["answer"], json!({}));
        ext.reply(204, json!({})).await;
        poll_until(&mut rt, 3.0, |h| h.catalog.manager.connect.is_none());
        reply_catalog(&http, integrations.clone(), json!([]), json!([]), None).await;
        poll_until(&mut rt, 3.0, |h| !h.catalog.manager.catalog_flight_active());

        // Typing into optional text and custom multiselect fields then clearing them sends explicit
        // empty values ("" and []), distinguishing cleared edits from untouched optional fields.
        click(&mut rt, "providers-connect-button", 3.5);
        rt.update(|h, _| {
            h.catalog.manager.select_method(1);
            *h.catalog.manager.form_text_edit_mut("optional_note") = rune::TextEdit::new("hello");
            *h.catalog.manager.form_text_edit_mut("optional_note") = rune::TextEdit::new("");
            *h.catalog.manager.form_text_edit_mut("custom_tags") = rune::TextEdit::new("tag1");
            *h.catalog.manager.form_text_edit_mut("custom_tags") = rune::TextEdit::new("");
        });
        rt.frame(3.5);
        click(&mut rt, "provider-auth-continue", 3.5);
        assert!(tick(&mut rt, 3.5));
        let ext_cleared = http.accept().await;
        assert_eq!(ext_cleared.body["methodID"], "ext");
        assert_eq!(
            ext_cleared.body["answer"],
            json!({ "optional_note": "", "custom_tags": [] })
        );
        ext_cleared.reply(204, json!({})).await;
        poll_until(&mut rt, 3.5, |h| h.catalog.manager.connect.is_none());
        reply_catalog(&http, integrations.clone(), json!([]), json!([]), None).await;
        poll_until(&mut rt, 3.5, |h| !h.catalog.manager.catalog_flight_active());

        // Closing the modal while a command POST is in flight aborts the HTTP socket immediately.
        click(&mut rt, "providers-connect-button", 4.0);
        click(&mut rt, "provider-auth-continue", 4.0);
        assert!(tick(&mut rt, 4.0));
        let cmd_post = http.accept().await;
        assert!(
            cmd_post
                .header
                .starts_with("POST /workspaces/ws1/instance/api/integration/acme/connect/command?"),
            "{}",
            cmd_post.header
        );
        click(&mut rt, "provider-auth-close", 4.0);
        assert!(rt.state.catalog.manager.connect.is_none());
        cmd_post.disconnected().await;

        // Already-requested account mutation dispatches even if the tab becomes hidden before poll,
        // and authority revocation while hidden aborts the underlying HTTP socket immediately.
        let http2 = Http::new().await;
        let mut rt2 = make_rt(http2.backend.clone());
        assert!(tick(&mut rt2, 1.0));
        let acc_integrations = json!([
            {
                "id": "openai",
                "name": "OpenAI",
                "methods": [{ "type": "key", "label": "API key" }],
                "connections": [
                    { "type": "credential", "id": "cred_1", "label": "Work", "method": "key" }
                ]
            }
        ]);
        let acc_providers =
            json!([{ "id": "openai", "integrationID": "openai", "name": "OpenAI" }]);
        reply_catalog(
            &http2,
            acc_integrations.clone(),
            acc_providers.clone(),
            json!([]),
            None,
        )
        .await;
        poll_until(&mut rt2, 1.0, |h| h.catalog.manager.snapshot.is_some());
        click(&mut rt2, "provider-account-remove-openai", 1.0);
        // Hint invalidates the catalog right before the tab becomes hidden: the queued account
        // mutation must trigger a hidden catalog refresh and then dispatch DELETE.
        rt2.update(|h, _| {
            assert!(h.target.hint("ws1"));
        });
        assert!(tick_with_visibility(&mut rt2, 1.0, false));
        reply_catalog(&http2, acc_integrations, acc_providers, json!([]), None).await;
        let deadline_acc = Instant::now() + Duration::from_secs(3);
        while rt2.state.catalog.manager.catalog_flight_active() {
            assert!(
                Instant::now() < deadline_acc,
                "hidden queued account remove catalog refresh did not settle"
            );
            let _ = tick_with_visibility(&mut rt2, 1.0, false);
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        assert!(rt2.state.catalog.manager.any_account_busy());
        let del_req = http2.accept().await;
        assert!(
            del_req
                .header
                .starts_with("DELETE /workspaces/ws1/instance/api/credential/cred_1 "),
            "{}",
            del_req.header
        );
        let app_state = crate::init();
        rt2.update(|h, _| {
            let moves = codenomad_client::stream::ProviderMoves::Sessions(vec![(
                "ws1".into(),
                "ses1".into(),
            )]);
            let backend = h.target.backend().clone();
            assert!(h.target.validate(
                &app_state,
                Some(&backend),
                &codenomad_client::stream::CatalogueChanges::None,
                &moves,
                &codenomad_client::stream::CatalogueChanges::None,
                None,
            ));
        });
        assert!(tick_with_visibility(&mut rt2, 1.1, false));
        assert!(!rt2.state.catalog.manager.any_account_busy());
        assert!(!rt2.state.catalog.manager.catalog_flight_active());
        del_req.disconnected().await;
    });
}
