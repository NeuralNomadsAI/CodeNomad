use super::*;
use crate::files::test_http::Http;
use codenomad_client::plugins::Scope;

#[test]
fn integrations_keep_the_display_across_reentry_and_reconcile_once() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session_directory = Some("/repo".into());
        let attestation = {
            let backend = backend.clone();
            tokio::spawn(async move { backend.attest_server().await })
        };
        let meta = http.accept().await;
        assert!(meta.header.starts_with("GET /api/meta "));
        meta.reply(
            200,
            json!({"serverId":"fixture","apiContract":1,"capabilities":["integrations"]}),
        )
        .await;
        attestation.await.unwrap().unwrap();

        let mut s = init_folded();
        s.status_services.plugins.expanded = true;
        s.status_services.bind(&backend);
        s.status_services.online(true);
        s.status_services.show(true);
        poll_at(&mut s, 1.0);
        let controls = || sample_controls_snapshot("/repo", true, false, Some(REV_A));
        let catalog = || {
            json!({
                "location":{"directory":"/repo"}, "catalog":{"state":"fresh","fetchedAt":"2026-11-30T12:00:00Z"},
                "ambiguousSources":[],
                "integrations":[{
                    "id":"acme", "displayName":"Acme", "family":"api", "app":{"name":"Acme"},
                    "catalogStatus":"stable", "configured":true, "plugin":{"declared":true,"runtime":"loaded","runtimeId":"acme-plugin"},
                    "state":"ok", "status":{"version":"1.0.0"}
                }]
            })
        };
        let request = http.accept().await;
        assert!(request.header.contains("/plugin-controls?"));
        request.reply(200, controls()).await;
        poll_until(&mut s, 1.0, |s| {
            s.status_services.plugins.snapshot.is_some()
        });
        let request = http.accept().await;
        assert!(request.header.contains("/integrations?"));
        assert!(
            request
                .header
                .to_ascii_lowercase()
                .contains("prefer: codenomad-cached-catalog")
        );
        request.reply(200, catalog()).await;
        poll_until(&mut s, 1.0, |s| {
            s.status_services.plugins.integrations.is_some()
                && s.status_services.plugins.snapshot.is_some()
        });
        http.quiet().await;
        let changed_at = "2026-11-30T12:01:00Z";
        s.status_services
            .event(&WorkspaceEvent::IntegrationCatalogChanged {
                fetched_at: changed_at.into(),
            });
        poll_at(&mut s, 1.0);
        let request = http.accept().await;
        assert!(request.header.contains("/integrations?"));
        assert_eq!(
            s.status_services
                .plugins
                .integrations
                .as_ref()
                .unwrap()
                .integrations[0]
                .display_name,
            "Acme"
        );
        let mut refreshed = catalog();
        refreshed["catalog"]["fetchedAt"] = json!(changed_at);
        refreshed["integrations"][0]["displayName"] = json!("Acme from refreshed catalogue");
        request.reply(200, refreshed).await;
        poll_until(&mut s, 1.0, |s| {
            s.status_services
                .plugins
                .integrations
                .as_ref()
                .unwrap()
                .integrations[0]
                .display_name
                == "Acme from refreshed catalogue"
        });

        s.status_services.show(false);
        backend.session = "ses_other".into();
        s.status_services.switch_session(&backend);
        s.status_services
            .event(&WorkspaceEvent::IntegrationsChanged {
                workspace_id: "owned".into(),
                session_id: Some(backend.session.clone()),
                directory: Some("/repo".into()),
            });
        s.status_services
            .event(&WorkspaceEvent::IntegrationsChanged {
                workspace_id: "owned".into(),
                session_id: None,
                directory: Some("/repo/other-checkout".into()),
            });
        s.status_services.show(true);
        poll_at(&mut s, 2.0);
        let request = http.accept().await;
        assert!(request.header.contains("/plugin-controls?"));
        request.reply(200, controls()).await;
        poll_until(&mut s, 2.0, |s| !s.status_services.plugins.reading());
        http.quiet().await;
        s.status_services.online(true);
        poll_at(&mut s, 2.0);
        let request = http.accept().await;
        assert!(request.header.contains("/integrations?"));
        let mut reattached = catalog();
        reattached["integrations"][0]["displayName"] = json!("Acme after handoff");
        reattached["catalog"]["fetchedAt"] = json!(changed_at);
        request.reply(200, reattached).await;
        poll_until(&mut s, 2.0, |s| {
            s.status_services
                .plugins
                .integrations
                .as_ref()
                .unwrap()
                .integrations[0]
                .display_name
                == "Acme after handoff"
        });

        // A hidden integration event marks the display stale without starting a request.
        s.status_services.show(false);
        s.status_services
            .event(&WorkspaceEvent::IntegrationsChanged {
                workspace_id: "owned".into(),
                session_id: None,
                directory: Some("/repo".into()),
            });
        poll_at(&mut s, 2.5);
        http.quiet().await;
        s.status_services.show(true);
        poll_at(&mut s, 3.0);
        let request = http.accept().await;
        assert!(request.header.contains("/plugin-controls?"));
        request.reply(200, controls()).await;
        poll_until(&mut s, 3.0, |s| !s.status_services.plugins.reading());
        let request = http.accept().await;
        assert!(request.header.contains("/integrations?"));
        assert_eq!(
            s.status_services
                .plugins
                .integrations
                .as_ref()
                .unwrap()
                .integrations[0]
                .display_name,
            "Acme after handoff"
        );
        request.reply(500, json!({})).await;

        // A completed, revisioned activation ACK also refreshes integrations without SSE.
        s.status_services.plugins.toggle_activation(
            "acme-plugin".into(),
            Scope::Project,
            false,
            false,
            &s.wake,
        );
        let patch = http.accept().await;
        assert!(
            patch
                .header
                .starts_with("PATCH /api/workspaces/owned/plugin-controls")
        );
        patch
            .reply(
                200,
                json!({
                    "snapshot":sample_controls_snapshot("/repo", false, false, Some(REV_B)),
                    "changed":true,
                    "reloadPending":false
                }),
            )
            .await;
        poll_until(&mut s, 4.0, |s| !s.status_services.plugins.write_active);
        let request = http.accept().await;
        assert!(request.header.contains("/integrations?"));
        let mut after_patch = catalog();
        after_patch["integrations"][0]["displayName"] = json!("Acme after PATCH");
        request.reply(200, after_patch).await;
        poll_until(&mut s, 4.0, |s| {
            s.status_services
                .plugins
                .integrations
                .as_ref()
                .unwrap()
                .integrations[0]
                .display_name
                == "Acme after PATCH"
        });
        let settled =
            super::super::barrier::settled_id(&super::super::barrier::Kind::Plugins, &backend.base);
        let source_write = super::super::barrier::try_begin(
            super::super::barrier::Kind::Plugins,
            &backend.base,
            settled,
            super::super::barrier::next_observer(),
            s.wake.clone(),
        )
        .unwrap();
        source_write.finish(Ok(()));
        poll_at(&mut s, 4.5);
        let request = http.accept().await;
        assert!(request.header.contains("/plugin-controls?"));
        request
            .reply(
                200,
                sample_controls_snapshot("/repo", false, false, Some(REV_A)),
            )
            .await;
        poll_until(&mut s, 4.5, |s| !s.status_services.plugins.reading());
        let request = http.accept().await;
        assert!(request.header.contains("/integrations?"));
        let mut catalog_new = catalog();
        catalog_new["integrations"][0]["displayName"] = json!("Acme updated");
        request.reply(200, catalog_new).await;
        poll_until(&mut s, 4.5, |s| {
            s.status_services
                .plugins
                .integrations
                .as_ref()
                .unwrap()
                .integrations[0]
                .display_name
                == "Acme updated"
        });
        http.quiet().await;

        // A deferred read must never occupy a shared slot after closing the panel.
        s.reads = crate::platform::reads::Reads::with_shared_limit(1);
        let (_cancel, alive) = codenomad_client::bounded(1);
        let permit = s.reads.background(&alive).await.unwrap();
        s.status_services
            .event(&WorkspaceEvent::IntegrationsChanged {
                workspace_id: "owned".into(),
                session_id: None,
                directory: Some("/repo".into()),
            });
        poll_at(&mut s, 5.0);
        s.status_services.show(false);
        drop(permit);
        http.quiet().await;

        let settled =
            super::super::barrier::settled_id(&super::super::barrier::Kind::Plugins, &backend.base);
        super::super::barrier::try_begin(
            super::super::barrier::Kind::Plugins,
            &backend.base,
            settled,
            super::super::barrier::next_observer(),
            s.wake.clone(),
        )
        .unwrap()
        .finish(Ok(()));
        s.status_services.show(true);
        poll_at(&mut s, 5.5);
        let request = http.accept().await;
        assert!(request.header.contains("/plugin-controls?"));
        request.reply(503, json!({})).await;
        poll_until(&mut s, 5.5, |s| {
            !s.status_services.plugins.reading() && s.status_services.plugins.write_unconfirmed
        });
        http.quiet().await;
        assert_eq!(
            s.status_services
                .plugins
                .integrations
                .as_ref()
                .unwrap()
                .integrations[0]
                .display_name,
            "Acme updated"
        );
    });
}

#[test]
fn same_checkout_session_switch_skips_redundant_integrations_read_when_none_configured() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session_directory = Some("/repo".into());
        let attestation = {
            let backend = backend.clone();
            tokio::spawn(async move { backend.attest_server().await })
        };
        http.accept()
            .await
            .reply(
                200,
                json!({"serverId":"fixture","apiContract":1,"capabilities":["integrations"]}),
            )
            .await;
        attestation.await.unwrap().unwrap();

        let mut s = init_folded();
        s.status_services.plugins.expanded = true;
        s.status_services.bind(&backend);
        s.status_services.online(true);
        s.status_services.show(true);
        poll_at(&mut s, 1.0);
        http.accept()
            .await
            .reply(
                200,
                sample_controls_snapshot("/repo", false, false, Some(REV_A)),
            )
            .await;
        poll_until(&mut s, 1.0, |s| {
            s.status_services.plugins.snapshot.is_some()
        });
        let req = http.accept().await;
        assert!(req.header.contains("/integrations?"));
        req.reply(
            200,
            json!({
                "location":{"directory":"/repo"},
                "catalog":{"state":"fresh","fetchedAt":"2026-11-30T12:00:00Z"},
                "ambiguousSources":[],
                "integrations":[{
                    "id":"acme", "displayName":"Acme", "family":"api", "app":{"name":"Acme"},
                    "catalogStatus":"stable", "configured":false, "plugin":{"declared":false},
                    "state":"absent"
                }]
            }),
        )
        .await;
        poll_until(&mut s, 1.0, |s| {
            s.status_services.plugins.integrations.is_some()
        });
        http.quiet().await;

        // Switching sessions in the same checkout with zero configured integrations must not re-read /integrations.
        backend.session = "ses_two".into();
        s.status_services.switch_session(&backend);
        s.status_services.online(true);
        poll_at(&mut s, 2.0);
        http.quiet().await;
    });
}
