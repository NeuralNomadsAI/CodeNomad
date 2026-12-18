use super::*;

#[test]
fn catalogue_move_revokes_authority_ready_before_cancel_deletes_and_stable_labels_hold() {
    platform::block_on(async {
        let http = Http::new().await;
        let integrations = json!([
            {
                "id": "openai",
                "name": "OpenAI",
                "methods": [{ "id": "codex", "type": "oauth", "label": "ChatGPT" }],
                "connections": [
                    { "type": "credential", "id": "cred_1", "label": "Work", "method": "key" },
                    { "type": "credential", "id": "cred_2", "label": "Work", "method": "key" },
                    { "type": "credential", "id": "cred_3", "label": "Work (2)", "method": "key" }
                ]
            }
        ]);
        let providers = json!([{ "id": "openai", "integrationID": "openai", "name": "OpenAI" }]);
        let selection = json!({ "supported": false, "enabled": false, "logins": {} });

        // Stable homonym labels keep identical numbering even when cred_2 moves to index 0 (active).
        let before = manager::unique_labels_stable(
            &["Work".into(), "Work".into(), "Work (2)".into()],
            &[
                "credential:cred_1".into(),
                "credential:cred_2".into(),
                "credential:cred_3".into(),
            ],
        );
        let after = manager::unique_labels_stable(
            &["Work".into(), "Work".into(), "Work (2)".into()],
            &[
                "credential:cred_2".into(),
                "credential:cred_1".into(),
                "credential:cred_3".into(),
            ],
        );
        assert_eq!(before, vec!["Work (1)", "Work (3)", "Work (2)"]);
        assert_eq!(after, vec!["Work (3)", "Work (1)", "Work (2)"]);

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

        // Rename click focuses input, and >256-char alias disables Save button.
        click(&mut rt, "provider-account-rename-openai", 1.0);
        rt.frame(1.0);
        assert!(
            rt.elements()
                .iter()
                .any(|e| { e.focused && e.path.contains("provider-account-rename-input-openai") })
        );
        let too_long = "a".repeat(257);
        rt.update(|h, _| {
            *h.catalog.manager.rename_text_mut("openai", "cred_1") = rune::TextEdit::new(too_long);
        });
        rt.frame(1.0);
        let a11y = rt.accessibility_json();
        let save = node(&a11y, "provider-account-rename-save-openai").unwrap();
        assert!(
            save["states"]
                .as_array()
                .is_some_and(|st| st.iter().any(|s| s == "disabled")),
            "{save}"
        );

        // Ready-before-cancel interleaving: deterministically wait until worker writes
        // Ready(OAuthStarted) into AuthHandover BEFORE UI clicks Close -> Close must spawn DELETE!
        click(&mut rt, "provider-account-add-openai", 2.0);
        click(&mut rt, "provider-auth-continue", 2.0);
        assert!(tick(&mut rt, 2.0));
        let post = http.accept().await;
        post.reply(
            200,
            json!({
                "location": { "directory": "/repo/a" },
                "data": {
                    "attemptID": "att_ready_first",
                    "url": "https://auth.example.test/ready",
                    "instructions": "Ready first",
                    "mode": "auto"
                }
            }),
        )
        .await;
        let deadline = Instant::now() + Duration::from_secs(3);
        while !rt.state.catalog.manager.auth_handover_ready() {
            assert!(
                Instant::now() < deadline,
                "worker never populated AuthHandover::Ready"
            );
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        click(&mut rt, "provider-auth-close", 2.0);
        let del = http.accept().await;
        assert!(
            del.header.starts_with(
                "DELETE /workspaces/ws1/instance/api/integration/openai/connect/oauth/att_ready_first?"
            ),
            "{}",
            del.header
        );
        del.reply(204, json!({})).await;

        // Invalid OAuth mode on a server reply with a valid attemptID cancels the attempt
        // immediately, and closing the modal while that cleanup DELETE is in flight does not
        // abort the DELETE socket.
        click(&mut rt, "provider-account-add-openai", 2.5);
        click(&mut rt, "provider-auth-continue", 2.5);
        assert!(tick(&mut rt, 2.5));
        let post_bad = http.accept().await;
        post_bad
            .reply(
                200,
                json!({
                    "location": { "directory": "/repo/a" },
                    "data": {
                        "attemptID": "att_bad_mode",
                        "url": "https://auth.example.test/bad",
                        "instructions": "Bad mode",
                        "mode": "unknown"
                    }
                }),
            )
            .await;
        let del_bad = http.accept().await;
        assert!(
            del_bad.header.starts_with(
                "DELETE /workspaces/ws1/instance/api/integration/openai/connect/oauth/att_bad_mode?"
            ),
            "{}",
            del_bad.header
        );
        click(&mut rt, "provider-auth-close", 2.5);
        assert!(rt.state.catalog.manager.connect.is_none());
        del_bad.reply(204, json!({})).await;

        // Opening a foreground OAuth popup tab immediately hides the originating tab (visible=false)
        // before the next poll: even if a passive invalidation hint arrives before that poll, the
        // queued OAuth submit must still refresh the catalog and dispatch while hidden; once active,
        // subsequent passive hints stay paused while hidden and ProviderMoves revokes immediately.
        click(&mut rt, "provider-account-add-openai", 3.0);
        click(&mut rt, "provider-auth-continue", 3.0);
        rt.update(|h, _| {
            assert!(h.target.hint("ws1"));
        });
        assert!(tick_with_visibility(&mut rt, 3.0, false));
        reply_catalog(
            &http,
            integrations.clone(),
            providers.clone(),
            json!([]),
            Some(("openai", selection.clone())),
        )
        .await;
        let deadline_reload = Instant::now() + Duration::from_secs(3);
        while rt.state.catalog.manager.catalog_flight_active() {
            assert!(
                Instant::now() < deadline_reload,
                "hidden queued-write catalog refresh did not settle"
            );
            let _ = tick_with_visibility(&mut rt, 3.0, false);
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        let post_move = http.accept().await;
        post_move
            .reply(
                200,
                json!({
                    "location": { "directory": "/repo/a" },
                    "data": {
                        "attemptID": "att_move",
                        "url": "https://auth.example.test/move",
                        "instructions": "Moving",
                        "mode": "auto"
                    }
                }),
            )
            .await;
        let deadline_hidden = Instant::now() + Duration::from_secs(3);
        while !rt
            .state
            .catalog
            .manager
            .connect
            .as_ref()
            .is_some_and(|f| f.stage == manager::AuthStage::Waiting)
        {
            assert!(
                Instant::now() < deadline_hidden,
                "hidden OAuth submit did not enter Waiting"
            );
            let _ = tick_with_visibility(&mut rt, 3.0, false);
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        let st_move = http.accept().await;
        st_move
            .reply(
                200,
                json!({ "location": { "directory": "/repo/a" }, "data": { "status": "pending" } }),
            )
            .await;
        let deadline_poll = Instant::now() + Duration::from_secs(3);
        while rt.state.catalog.manager.poll_flight_active() {
            assert!(
                Instant::now() < deadline_poll,
                "hidden OAuth status poll did not settle"
            );
            let _ = tick_with_visibility(&mut rt, 3.0, false);
            tokio::time::sleep(Duration::from_millis(2)).await;
        }

        // Passive invalidation while hidden (visible=false) does NOT launch a catalog GET.
        rt.update(|h, _| {
            assert!(h.target.hint("ws1"));
        });
        let _ = tick_with_visibility(&mut rt, 3.2, false);
        assert!(!rt.state.catalog.manager.catalog_flight_active());
        assert!(rt.state.catalog.manager.connect.is_some());
        http.quiet().await;

        // Catalogue ProviderMoves while hidden revokes authority immediately and sends DELETE.
        let app_state = crate::init();
        rt.update(|h, _| {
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
        assert!(tick_with_visibility(&mut rt, 3.3, false));
        assert!(rt.state.catalog.manager.connect.is_none());
        let del_move = http.accept().await;
        assert!(
            del_move.header.starts_with(
                "DELETE /workspaces/ws1/instance/api/integration/openai/connect/oauth/att_move?"
            ),
            "{}",
            del_move.header
        );
        del_move.reply(204, json!({})).await;
        assert!(!rt.state.catalog.manager.catalog_flight_active());
        http.quiet().await;

        // Returning to visible resumes reload; paired server-rs 404 {"error":"Not found"}
        // surfaces the unsupported alert while keeping Refresh enabled.
        assert!(tick(&mut rt, 4.0));
        let ses = http.accept().await;
        ses.reply(
            200,
            json!({ "data": { "id": "ses1", "location": { "directory": "/repo/b" } } }),
        )
        .await;
        for _ in 0..4 {
            let req = http.accept().await;
            req.reply(404, json!({ "error": "Not found" })).await;
        }
        poll_until(&mut rt, 4.0, |h| h.catalog.manager.load_error.is_some());
        let tree = rt.accessibility_json().to_string();
        assert!(
            tree.contains(t("integrations.connection.unsupported")),
            "{tree}"
        );
        let a11y = rt.accessibility_json();
        let refresh = node(&a11y, "providers-refresh").unwrap();
        assert!(
            !refresh["states"]
                .as_array()
                .is_some_and(|st| st.iter().any(|s| s == "disabled")),
            "{refresh}"
        );
    });
}
