use super::*;

async fn loaded(
    http: &Http,
    integrations: Value,
    providers: Value,
    models: Value,
) -> Runtime<Harness> {
    let mut rt = make_rt(http.backend.clone());
    tick(&mut rt, 1.0);
    reply_catalog(http, integrations, providers, models, None).await;
    poll_until(&mut rt, 1.0, |h| h.catalog.manager.snapshot.is_some());
    rt
}

#[test]
fn audit_prefs_refresh_revokes_a_removed_connection_method() {
    platform::block_on(async {
        let http = Http::new().await;
        let integrations = json!([{"id":"demo","methods":[
            {"type":"command","id":"cli","label":"CLI","command":["demo","login"]}
        ]}]);
        let mut rt = loaded(&http, integrations, json!([]), json!([])).await;
        click(&mut rt, "providers-connect-button", 1.0);
        rt.update(|h, _| {
            h.target.hint("ws1");
        });
        tick(&mut rt, 1.1);
        let updated = json!([{"id":"demo","methods":[{"type":"key"}]}]);
        reply_catalog(&http, updated, json!([]), json!([]), None).await;
        poll_until(&mut rt, 1.2, |h| !h.catalog.manager.catalog_flight_active());
        if rt.find("provider-auth-command-preview").is_some() {
            click(&mut rt, "provider-auth-continue", 1.2);
            tick(&mut rt, 1.2);
        }
        http.quiet().await;
    });
}

#[test]
fn audit_prefs_changing_method_does_not_submit_the_new_method() {
    platform::block_on(async {
        let http = Http::new().await;
        let integrations = json!([{"id":"demo","methods":[
            {"type":"external","id":"first","label":"First"},
            {"type":"command","id":"second","label":"Second","command":["demo","login"]}
        ]}]);
        let mut rt = loaded(&http, integrations.clone(), json!([]), json!([])).await;
        click(&mut rt, "providers-connect-button", 1.0);
        click(&mut rt, "provider-auth-continue", 1.0);
        rt.update(|h, _| {
            h.target.hint("ws1");
        });
        tick(&mut rt, 1.1);
        click(&mut rt, "provider-auth-method-trigger", 1.1);
        let option = rt
            .elements()
            .into_iter()
            .find(|e| e.role == "option" && e.label.as_deref() == Some("Second"))
            .unwrap();
        let [x, y, w, h] = option.rect;
        rt.pointer_down(x + w * 0.5, y + h * 0.5);
        rt.pointer_up(x + w * 0.5, y + h * 0.5);
        rt.frame(1.1);
        assert!(rt.find("provider-auth-command-preview").is_some());
        reply_catalog(&http, integrations, json!([]), json!([]), None).await;
        poll_until(&mut rt, 1.2, |h| !h.catalog.manager.catalog_flight_active());
        http.quiet().await;
    });
}

#[test]
fn audit_prefs_completed_oauth_code_is_not_cancelled() {
    platform::block_on(async {
        let http = Http::new().await;
        let integrations = json!([{"id":"demo","methods":[{"type":"oauth","id":"login"}]}]);
        let mut rt = loaded(&http, integrations, json!([]), json!([])).await;
        click(&mut rt, "providers-connect-button", 1.0);
        click(&mut rt, "provider-auth-continue", 1.0);
        tick(&mut rt, 1.0);
        http.accept()
            .await
            .reply(
                200,
                json!({
                    "location":{"directory":"/repo/a"},
                    "data":{"attemptID":"done","mode":"code","url":"https://demo.example.test"}
                }),
            )
            .await;
        poll_until(&mut rt, 1.1, |h| {
            h.catalog.manager.connect.as_ref().unwrap().stage == manager::AuthStage::Code
        });
        rt.update(|h, _| {
            *h.catalog.manager.connect_oauth_code_mut() = TextEdit::new("fixture");
            h.catalog.manager.request_submit_oauth_code();
        });
        tick(&mut rt, 1.2);
        let complete = http.accept().await;
        assert!(complete.header.contains("/oauth/done/complete?"));
        complete.reply(204, json!({})).await;
        // A hidden document defers the passive catalogue GET.
        crate::files::test_http::wait(async {
            while rt.state.catalog.manager.connect.is_some() {
                tick_with_visibility(&mut rt, 1.3, false);
                tokio::task::yield_now().await;
            }
        })
        .await;
        http.quiet().await;
    });
}

#[test]
fn audit_prefs_refresh_failure_is_visible_inside_connect_dialog() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut integrations = json!([{"id":"demo","methods":[
            {"type":"key"}, {"type":"external","id":"other","label":"Other"}
        ]}]);
        let mut rt = loaded(&http, integrations.clone(), json!([]), json!([])).await;
        click(&mut rt, "providers-connect-button", 1.0);
        rt.update(|h, _| {
            *h.catalog.manager.connect_api_key_mut() = TextEdit::new("fixture");
            h.target.hint("ws1");
        });
        tick(&mut rt, 1.1);
        http.accept().await.reply(503, json!({})).await;
        poll_until(&mut rt, 1.2, |h| !h.catalog.manager.catalog_flight_active());
        let tree = rt.accessibility_json();
        let dialog = node(&tree, "provider-auth-dialog").unwrap();
        assert!(
            dialog
                .to_string()
                .contains(t("settings.providers.errors.loadFailed")),
            "Continue is blocked but the catalogue error is outside the modal: {dialog}"
        );
        click(&mut rt, "providers-refresh", 1.2);
        tick(&mut rt, 1.3);
        integrations[0]["methods"].as_array_mut().unwrap().reverse();
        reply_catalog(&http, integrations, json!([]), json!([]), None).await;
        poll_until(&mut rt, 1.4, |h| !h.catalog.manager.catalog_flight_active());
        click(&mut rt, "provider-auth-continue", 1.4);
        tick(&mut rt, 1.4);
        let request = http.accept().await;
        assert!(request.header.contains("/integration/demo/connect/key?"));
        assert_eq!(request.body["key"], "fixture");
    });
}

#[test]
fn audit_prefs_account_rename_respects_relay_utf16_limit() {
    platform::block_on(async {
        let http = Http::new().await;
        let integrations = json!([{"id":"demo","connections":[
            {"type":"credential","id":"c1","label":"Work"}
        ]}]);
        let mut rt = loaded(&http, integrations, json!([]), json!([])).await;
        click(&mut rt, "provider-account-rename-demo", 1.0);
        rt.update(|h, _| {
            *h.catalog.manager.rename_text_mut("demo", "c1") =
                TextEdit::new(format!("{}a", "🌍".repeat(128)));
        });
        rt.frame(1.1);
        let tree = rt.accessibility_json();
        let save = node(&tree, "provider-account-rename-save-demo").unwrap();
        assert!(
            save["states"]
                .as_array()
                .is_some_and(|s| s.iter().any(|v| v == "disabled"))
        );
    });
}

#[test]
fn audit_prefs_shared_integration_distinguishes_same_named_models() {
    platform::block_on(async {
        let http = Http::new().await;
        let providers =
            json!([{"id":"a","integrationID":"demo"},{"id":"b","integrationID":"demo"}]);
        let models = json!([{"id":"same","providerID":"a"},{"id":"same","providerID":"b"}]);
        let mut rt = loaded(&http, json!([{"id":"demo"}]), providers, models).await;
        click(&mut rt, "provider-manage-models-demo", 1.0);
        let labels: Vec<_> = rt
            .elements()
            .iter()
            .filter(|e| e.role == "checkbox")
            .filter_map(|e| e.label.clone())
            .collect();
        assert_eq!(labels.len(), 2);
        assert_ne!(
            labels[0], labels[1],
            "the two switches affect different providers"
        );
    });
}

#[test]
fn audit_prefs_untouched_custom_multiselect_preserves_option_with_comma() {
    platform::block_on(async {
        let http = Http::new().await;
        let integrations = json!([{"id":"demo","methods":[{
            "type":"external","id":"ext","form":[
                {"key":"tags","type":"multiselect","custom":true,"options":[],"default":["A,B"]}
            ]
        }]}]);
        let mut rt = loaded(&http, integrations, json!([]), json!([])).await;
        click(&mut rt, "providers-connect-button", 1.0);
        click(&mut rt, "provider-auth-continue", 1.0);
        tick(&mut rt, 1.1);
        let request = http.accept().await;
        assert_eq!(request.body["answer"]["tags"], json!(["A,B"]));
    });
}
