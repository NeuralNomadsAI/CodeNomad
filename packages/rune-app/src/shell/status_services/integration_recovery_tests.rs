use super::{
    integration_tests::{
        ACCEPT, HOST_ACTION, HOST_TRIGGER, catalog, click, controls, open_menu, poll, setup, until,
    },
    plugins::{ADD_TRIGGER, CATALOG_CLOSE, REVISION_RETRY_DELAYS_S},
};
use crate::files::test_http::Http;
use codenomad_client::{
    plugins::Scope,
    settings::integrations::{CatalogState, IntegrationsSnapshot},
    transport::WorkspaceEvent,
};
use serde_json::{Value, json};

fn has_prefer_header(header: &str) -> bool {
    header
        .lines()
        .any(|line| line.to_ascii_lowercase().starts_with("prefer:"))
}

fn disabled_controls_json(expected_revision: Option<&str>) -> Value {
    let mut disabled = controls();
    disabled["targets"][0]["expectedRevision"] = match expected_revision {
        Some(rev) => json!(rev),
        None => Value::Null,
    };
    disabled["runtime"]
        .as_array_mut()
        .unwrap()
        .retain(|r| r["id"] != "blender-plugin");
    disabled["configured"]["sources"][1]["pluginId"] = Value::Null;
    disabled["configured"]["sources"][1]["expectedRevision"] = match expected_revision {
        Some(rev) => json!(rev),
        None => Value::Null,
    };
    disabled["configured"]["rules"] = json!([{
        "selector": "blender-plugin",
        "enabled": false,
        "scope": "global",
        "path": "/home/opencode.json",
        "entryIndex": 2
    }]);
    disabled["controls"][1]["global"] = json!("disabled");
    disabled["controls"][1]["effective"] = json!("disabled");
    disabled["controls"][1]["runtime"] = Value::Null;
    disabled
}

#[test]
fn host_install_holds_back_sse_integration_refresh_until_settled() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut rt = setup(&http).await;

        open_menu(&mut rt, HOST_TRIGGER, 1.0);
        click(&mut rt, HOST_ACTION, 1.0);
        poll(&mut rt, 1.7);
        click(&mut rt, ACCEPT, 1.7);

        let install_req = http.accept().await;
        assert!(install_req.header.starts_with(
            "POST /api/workspaces/owned/integrations/blender/install-host?directory=%2Frepo "
        ));

        // An SSE status/hosts change while install-host is unresolved must NOT trigger a premature GET /integrations.
        rt.update(|s, _| {
            s.status_services
                .event(&WorkspaceEvent::IntegrationsChanged {
                    workspace_id: "owned".into(),
                    session_id: None,
                    directory: Some("/repo".into()),
                });
        });
        poll(&mut rt, 1.8);
        assert!(
            !rt.state.status_services.plugins.catalog_reading(),
            "must hold back integrations refresh while host install is in flight"
        );
        http.quiet().await;

        install_req
            .reply(200, json!({"outcome": "installed"}))
            .await;
        until(&mut rt, 1.9, |s| {
            s.status_services.plugins.catalog_reading()
        });
        let reading = http.accept().await;
        assert!(
            reading
                .header
                .starts_with("GET /api/workspaces/owned/integrations?")
        );
        let mut updated = catalog();
        updated["integrations"][0]["status"]["host"] = json!({"state": "ok"});
        reading.reply(200, updated).await;
        until(&mut rt, 1.9, |s| {
            s.status_services.plugins.integrations_writable()
        });
        http.quiet().await;
    });
}

#[test]
fn failed_host_install_and_pre_dispatch_cancellation_resume_integration_refreshes() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut rt = setup(&http).await;

        // Case A: HTTP 500 failure resumes /integrations refresh and unlocks integrations_writable.
        open_menu(&mut rt, HOST_TRIGGER, 1.0);
        click(&mut rt, HOST_ACTION, 1.0);
        poll(&mut rt, 1.7);
        click(&mut rt, ACCEPT, 1.7);
        let install_500 = http.accept().await;
        assert!(install_500.header.contains("/install-host?"));
        install_500.reply(500, json!({"error": "boom"})).await;
        until(&mut rt, 1.8, |s| {
            s.status_services.plugins.catalog_reading()
        });
        let after_500 = http.accept().await;
        assert!(after_500.header.contains("/integrations?"));
        after_500.reply(200, catalog()).await;
        until(&mut rt, 1.8, |s| {
            s.status_services.plugins.integrations_writable()
        });

        // Case B: 200 {"outcome": "failed"} resumes /integrations refresh.
        open_menu(&mut rt, HOST_TRIGGER, 2.0);
        click(&mut rt, HOST_ACTION, 2.0);
        poll(&mut rt, 2.7);
        click(&mut rt, ACCEPT, 2.7);
        let install_failed = http.accept().await;
        assert!(install_failed.header.contains("/install-host?"));
        install_failed
            .reply(200, json!({"outcome": "failed"}))
            .await;
        until(&mut rt, 2.8, |s| {
            s.status_services.plugins.catalog_reading()
        });
        let after_failed = http.accept().await;
        assert!(after_failed.header.contains("/integrations?"));
        after_failed.reply(200, catalog()).await;
        until(&mut rt, 2.8, |s| {
            s.status_services.plugins.integrations_writable()
        });

        // Case C: Pre-dispatch cancellation (revoked before async task claims dispatch)
        // never sends POST /install-host, clears flight, and resumes /integrations refresh.
        open_menu(&mut rt, HOST_TRIGGER, 3.0);
        click(&mut rt, HOST_ACTION, 3.0);
        poll(&mut rt, 3.7);
        rt.update(|s, tx| {
            let wake = s.wake.clone();
            let release_dispatch = s.status_services.plugins.hold_next_integration_dispatch();
            s.status_services
                .plugins
                .confirm_integration_install(&wake, tx);
            s.status_services.plugins.revoke_integration_consent();
            drop(release_dispatch);
        });
        until(&mut rt, 3.8, |s| {
            s.status_services.plugins.catalog_reading()
        });
        let after_cancel = http.accept().await;
        assert!(
            after_cancel
                .header
                .starts_with("GET /api/workspaces/owned/integrations?"),
            "pre-dispatch cancellation must skip POST and resume GET /integrations, got {}",
            after_cancel.header
        );
        after_cancel.reply(200, catalog()).await;
        until(&mut rt, 3.8, |s| {
            s.status_services.plugins.integrations_writable()
        });
        http.quiet().await;
    });
}

#[test]
fn stale_integrations_read_is_discarded_while_host_install_is_in_flight() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut rt = setup(&http).await;

        open_menu(&mut rt, HOST_TRIGGER, 1.0);
        click(&mut rt, HOST_ACTION, 1.0);
        poll(&mut rt, 1.7);
        click(&mut rt, ACCEPT, 1.7);
        let install_req = http.accept().await;
        assert!(install_req.header.contains("/install-host?"));

        // Inject a stale completed integrations_read while host install is in flight.
        let stale_snap = IntegrationsSnapshot {
            directory: "/repo".into(),
            catalog_state: CatalogState::Unavailable,
            fetched_at: Some("1999-01-01T00:00:00Z".into()),
            integrations: Vec::new(),
            ambiguous_sources: Vec::new(),
        };
        rt.update(|s, _| {
            s.status_services
                .plugins
                .inject_stale_integrations_read(Some(stale_snap));
        });
        poll(&mut rt, 1.8);

        let current = rt
            .state
            .status_services
            .plugins
            .integrations
            .as_ref()
            .expect("integrations snapshot must remain intact");
        assert_eq!(
            current.catalog_state,
            CatalogState::Fresh,
            "stale integrations_read must be discarded while host install is in flight"
        );
        assert_eq!(current.integrations.len(), 3);
        assert!(
            !rt.state.status_services.plugins.catalog_reading(),
            "must not start a new /integrations read while host install is still in flight"
        );
        http.quiet().await;

        // Settling host install triggers the fresh GET /integrations.
        install_req
            .reply(200, json!({"outcome": "installed"}))
            .await;
        until(&mut rt, 1.9, |s| {
            s.status_services.plugins.catalog_reading()
        });
        let fresh = http.accept().await;
        assert!(fresh.header.contains("/integrations?"));
        fresh.reply(200, catalog()).await;
        until(&mut rt, 1.9, |s| {
            s.status_services.plugins.integrations_writable()
        });
        http.quiet().await;
    });
}

#[test]
fn open_catalog_recovers_from_failed_and_unavailable_without_prefer_header_or_loop() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut rt = setup(&http).await;

        // Reopening from integrations_failed triggers one recovery read without Prefer header.
        rt.update(|s, _| {
            s.status_services.plugins.integrations_failed = true;
        });
        open_menu(&mut rt, ADD_TRIGGER, 1.0);
        click(&mut rt, "plugins-add-integration", 1.0);
        poll(&mut rt, 1.1);
        assert!(rt.state.status_services.plugins.catalog_reading());
        let first = http.accept().await;
        assert!(first.header.contains("/integrations?"));
        assert!(
            !has_prefer_header(&first.header),
            "catalog recovery must not send Prefer cached-catalog header: {}",
            first.header
        );

        // Server replies with CatalogState::Unavailable: must clear integrations_failed and NOT loop.
        let mut unavail = catalog();
        unavail["catalog"] = json!({"state": "unavailable"});
        first.reply(200, unavail).await;
        until(&mut rt, 1.2, |s| {
            !s.status_services.plugins.catalog_reading()
        });
        assert!(!rt.state.status_services.plugins.integrations_failed);
        assert_eq!(
            rt.state
                .status_services
                .plugins
                .integrations
                .as_ref()
                .map(|s| s.catalog_state),
            Some(CatalogState::Unavailable)
        );
        poll(&mut rt, 1.3);
        poll(&mut rt, 2.0);
        assert!(!rt.state.status_services.plugins.catalog_reading());
        http.quiet().await;

        // Closing and reopening while still Unavailable performs one fresh recovery read without Prefer.
        click(&mut rt, CATALOG_CLOSE, 2.1);
        open_menu(&mut rt, ADD_TRIGGER, 2.2);
        click(&mut rt, "plugins-add-integration", 2.2);
        poll(&mut rt, 2.3);
        assert!(rt.state.status_services.plugins.catalog_reading());
        let second = http.accept().await;
        assert!(second.header.contains("/integrations?"));
        assert!(
            !has_prefer_header(&second.header),
            "reopening Unavailable catalog must not send Prefer cached-catalog header: {}",
            second.header
        );
        second.reply(200, catalog()).await;
        until(&mut rt, 2.4, |s| {
            s.status_services.plugins.catalog_writable()
        });
        http.quiet().await;
    });
}

#[test]
fn catalog_refresh_preserves_unconfirmed_revision_backoff_and_recovers_after_failure() {
    let rev_b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let rev_c = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut rt = setup(&http).await;

        // 1. Toggle Blender off; PATCH replies with reloadPending=true and missing expectedRevision
        // so PR #2152 arms unconfirmed_revision_scope = Some(Scope::Global).
        rt.update(|s, _| {
            s.status_services.plugins.toggle_activation(
                "blender-plugin".into(),
                Scope::Global,
                false,
                false,
                &s.wake,
            );
        });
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
                    "snapshot": disabled_controls_json(None),
                    "changed": true,
                    "reloadPending": true
                }),
            )
            .await;
        until(&mut rt, 1.1, |s| s.status_services.plugins.reading());
        assert!(rt.state.status_services.plugins.write_unconfirmed);
        assert!(!rt.state.status_services.plugins.failed);
        assert_eq!(
            rt.state
                .status_services
                .plugins
                .unconfirmed_revision_scope(),
            Some(Scope::Global)
        );

        // 2. While the controls read is in flight, opening/refreshing catalog must NOT set dirty=true
        // (which would discard the in-flight read) and must NOT clear unconfirmed_revision_scope.
        let inflight_ctrl = http.accept().await;
        assert!(inflight_ctrl.header.contains("/plugin-controls?"));
        rt.update(|s, tx| {
            s.status_services.plugins.integrations_failed = true;
            s.status_services.plugins.open_catalog(tx);
            s.status_services.plugins.refresh_catalog();
        });
        assert!(
            !rt.state.status_services.plugins.dirty(),
            "refresh_catalog must not set dirty while a controls read is already in flight"
        );
        assert_eq!(
            rt.state
                .status_services
                .plugins
                .unconfirmed_revision_scope(),
            Some(Scope::Global)
        );

        // 3. Reply with a pre-reload snapshot (still missing expectedRevision, old enabled state).
        // Because unconfirmed_revision_scope was preserved, the pre-reload snapshot is rejected,
        // the toggle stays disabled, and backoff retry is scheduled.
        let mut pre_reload = controls();
        pre_reload["targets"][0]["expectedRevision"] = Value::Null;
        inflight_ctrl.reply(200, pre_reload).await;
        until(&mut rt, 1.2, |s| {
            !s.status_services.plugins.reading()
                && s.status_services.plugins.revision_retry_at().is_some()
        });
        assert!(rt.state.status_services.plugins.write_unconfirmed);
        assert!(!rt.state.status_services.plugins.failed);
        assert_eq!(
            rt.state
                .status_services
                .plugins
                .unconfirmed_revision_scope(),
            Some(Scope::Global)
        );
        assert_eq!(
            rt.state
                .status_services
                .plugins
                .snapshot
                .as_ref()
                .unwrap()
                .controls[1]
                .global,
            codenomad_client::plugins::ScopeRuleState::Disabled,
            "pre-reload snapshot must not revert the user's toggle"
        );

        // 4. Opening/refreshing catalog during revision backoff must preserve unconfirmed_revision_scope
        // and the backoff timer without firing a premature GET /plugin-controls.
        let retry_due = rt
            .state
            .status_services
            .plugins
            .revision_retry_at()
            .unwrap();
        rt.update(|s, tx| {
            s.status_services.plugins.open_catalog(tx);
            s.status_services.plugins.refresh_catalog();
        });
        poll(&mut rt, 1.3);
        assert_eq!(
            rt.state
                .status_services
                .plugins
                .unconfirmed_revision_scope(),
            Some(Scope::Global)
        );
        assert_eq!(
            rt.state.status_services.plugins.revision_retry_at(),
            Some(retry_due)
        );
        http.quiet().await;

        // 5. Once backoff expires and the post-reload controls snapshot confirms REV_B,
        // /integrations automatically refreshes without Prefer header.
        poll(&mut rt, retry_due + 0.05);
        let confirmed_ctrl = http.accept().await;
        assert!(confirmed_ctrl.header.contains("/plugin-controls?"));
        confirmed_ctrl
            .reply(200, disabled_controls_json(Some(rev_b)))
            .await;
        until(&mut rt, retry_due + 0.1, |s| {
            s.status_services.plugins.catalog_reading()
        });
        assert!(!rt.state.status_services.plugins.write_unconfirmed);
        assert_eq!(
            rt.state
                .status_services
                .plugins
                .unconfirmed_revision_scope(),
            None
        );
        let ints = http.accept().await;
        assert!(ints.header.contains("/integrations?"));
        assert!(
            !has_prefer_header(&ints.header),
            "post-backoff catalog refresh must not send Prefer cached-catalog header: {}",
            ints.header
        );
        ints.reply(200, catalog()).await;
        until(&mut rt, retry_due + 0.15, |s| {
            s.status_services.plugins.catalog_writable()
        });

        // 6. Exhaust all revision backoff retries so failed == true while write_unconfirmed == true.
        // Then refresh_catalog() MUST delegate to request_refresh() and recover cleanly.
        let mut now = retry_due + 1.0;
        rt.update(|s, _| {
            s.status_services.plugins.toggle_activation(
                "blender-plugin".into(),
                Scope::Global,
                true,
                false,
                &s.wake,
            );
        });
        let patch2 = http.accept().await;
        let mut enabled_no_rev = controls();
        enabled_no_rev["targets"][0]["expectedRevision"] = Value::Null;
        patch2
            .reply(
                200,
                json!({
                    "snapshot": enabled_no_rev,
                    "changed": true,
                    "reloadPending": true
                }),
            )
            .await;
        for step in 0..=REVISION_RETRY_DELAYS_S.len() {
            until(&mut rt, now, |s| s.status_services.plugins.reading());
            let req = http.accept().await;
            assert!(req.header.contains("/plugin-controls?"));
            req.reply(200, enabled_no_rev.clone()).await;
            if step < REVISION_RETRY_DELAYS_S.len() {
                until(&mut rt, now, |s| {
                    !s.status_services.plugins.reading()
                        && s.status_services.plugins.revision_retry_at().is_some()
                });
                now = rt
                    .state
                    .status_services
                    .plugins
                    .revision_retry_at()
                    .unwrap()
                    + 0.05;
            } else {
                until(&mut rt, now, |s| s.status_services.plugins.failed);
            }
        }
        assert!(rt.state.status_services.plugins.failed);
        assert!(rt.state.status_services.plugins.write_unconfirmed);
        assert_eq!(
            rt.state
                .status_services
                .plugins
                .unconfirmed_revision_scope(),
            Some(Scope::Global)
        );

        rt.update(|s, _| s.status_services.plugins.refresh_catalog());
        poll(&mut rt, now + 0.1);
        assert!(!rt.state.status_services.plugins.failed);
        assert_eq!(
            rt.state
                .status_services
                .plugins
                .unconfirmed_revision_scope(),
            None
        );
        let recover_ctrl = http.accept().await;
        assert!(recover_ctrl.header.contains("/plugin-controls?"));
        let mut recovered = controls();
        recovered["targets"][0]["expectedRevision"] = json!(rev_c);
        recover_ctrl.reply(200, recovered).await;
        until(&mut rt, now + 0.2, |s| {
            s.status_services.plugins.catalog_reading()
        });
        let recover_ints = http.accept().await;
        assert!(recover_ints.header.contains("/integrations?"));
        assert!(!has_prefer_header(&recover_ints.header));
        recover_ints.reply(200, catalog()).await;
        until(&mut rt, now + 0.25, |s| {
            s.status_services.plugins.catalog_writable()
        });
        http.quiet().await;
    });
}
