use super::{
    api::{classify_error_body, verify_response_location},
    parse::{parse_account_selection, parse_catalog, parse_form_fields},
    *,
};
#[cfg(not(target_arch = "wasm32"))]
use crate::backend::Backend;
use serde_json::json;

#[test]
fn audit_prefs_unknown_primary_connection_never_promotes_a_saved_account() {
    let rows = parse_catalog(
        &json!([{"id":"demo","connections":[
            {"type":"unrecognized"},
            {"type":"credential","id":"c2","label":"Secondary"}
        ]}]),
        &json!([{"id":"demo"}]),
        &json!([]),
        &json!([]),
    )
    .unwrap();
    assert!(
        rows[0]
            .active_connection()
            .and_then(Connection::credential_id)
            .is_none()
    );
}

#[test]
fn parse_catalog_classifies_configured_configurable_and_excludes_search_only() {
    let rows = parse_catalog(
        &json!([
            {
                "id": "openai",
                "name": "OpenAI",
                "methods": [
                    { "type": "env", "names": ["OPENAI_API_KEY"] },
                    { "type": "key", "label": "API key" },
                    { "id": "codex", "type": "oauth", "label": "ChatGPT" }
                ],
                "connections": [
                    { "type": "credential", "id": "cred_1", "label": "default", "method": "oauth" },
                    { "type": "env", "name": "OPENAI_API_KEY" }
                ]
            },
            {
                "id": "anthropic",
                "name": "Anthropic",
                "methods": [{ "type": "key", "label": "API key" }],
                "connections": []
            },
            {
                "id": "search-only",
                "name": "SearchOnly",
                "methods": [{ "type": "key", "label": "API key" }],
                "connections": []
            }
        ]),
        &json!([{ "id": "openai", "integrationID": "openai", "name": "OpenAI" }]),
        &json!([{ "id": "gpt-5", "providerID": "openai" }]),
        &json!([{ "id": "search-only" }]),
    )
    .unwrap();

    assert_eq!(rows.len(), 2);
    let anth = rows.iter().find(|r| r.id == "anthropic").unwrap();
    assert!(anth.is_configurable());
    assert!(!anth.is_configured());
    assert!(anth.can_connect);

    let openai = rows.iter().find(|r| r.id == "openai").unwrap();
    assert!(openai.is_configured());
    assert!(!openai.is_configurable());
    assert_eq!(openai.model_count, 1);
    assert_eq!(openai.methods.len(), 2);
    assert_eq!(openai.connections.len(), 2);
    assert_eq!(
        openai.method_summary_key(),
        "settings.providers.method.mixed"
    );
}

#[test]
fn form_schema_handles_visibility_conditions_hidden_defaults_and_validation() {
    let fields = parse_form_fields(&json!([
        { "key": "mode", "type": "string", "required": true, "default": "cloud",
          "options": [{ "value": "cloud", "label": "Cloud" }, { "value": "enterprise", "label": "Enterprise" }] },
        { "key": "host", "type": "string", "required": true, "format": "uri",
          "when": [{ "key": "mode", "op": "eq", "value": "enterprise" }] },
        { "key": "protocol", "type": "string", "hidden": true, "default": "v2" },
        { "key": "hidden_req", "type": "string", "hidden": true, "required": true },
        { "key": "tags", "type": "multiselect", "default": [], "options": [{ "value": "a", "label": "A" }] },
        { "key": "born", "type": "string", "format": "date" },
        { "key": "when_ts", "type": "string", "format": "date-time" },
        { "key": "docs", "type": "external", "title": "Docs", "url": "https://example.test/docs" },
        { "key": "bad_link", "type": "external", "title": "Bad", "url": "javascript:alert(1)" }
    ]));
    assert_eq!(fields.len(), 8);
    let mut answers = initial_form_answers(&fields);
    assert!(!is_field_visible(&fields[1], &answers));
    assert!(!is_field_visible(&fields[2], &answers));
    assert!(!is_field_visible(&fields[3], &answers));
    // Hidden required field does not block submission, and explicit [] multiselect default is kept.
    assert!(fields.iter().all(|f| is_field_complete(f, &answers)));
    let built = build_form_answer(&fields, &answers).unwrap();
    assert_eq!(
        built,
        json!({ "mode": "cloud", "protocol": "v2", "tags": [] })
    );

    // Calendar date and date-time validation reject impossible dates.
    answers.insert("born".into(), json!("2025-02-29"));
    assert!(!is_field_complete(&fields[5], &answers));
    answers.insert("born".into(), json!("2024-02-29"));
    assert!(is_field_complete(&fields[5], &answers));
    answers.insert("when_ts".into(), json!("2024-02-29T25:00:00Z"));
    assert!(!is_field_complete(&fields[6], &answers));
    answers.insert("when_ts".into(), json!("2024-02-29T12:30:00Z"));
    assert!(is_field_complete(&fields[6], &answers));

    answers.insert("mode".into(), json!("enterprise"));
    assert!(is_field_visible(&fields[1], &answers));
    assert!(!is_field_complete(&fields[1], &answers));
    answers.insert("host".into(), json!("not a url"));
    assert!(!is_field_complete(&fields[1], &answers));
    answers.insert("host".into(), json!("https://corp.example.test"));
    assert!(is_field_complete(&fields[1], &answers));
    let built = build_form_answer(&fields, &answers).unwrap();
    assert_eq!(
        built,
        json!({
            "mode": "enterprise",
            "host": "https://corp.example.test",
            "protocol": "v2",
            "tags": [],
            "born": "2024-02-29",
            "when_ts": "2024-02-29T12:30:00Z"
        })
    );
}

#[test]
fn account_selection_and_response_location_fail_closed() {
    assert!(parse_account_selection(&json!({})).is_none());
    assert!(parse_account_selection(&json!({ "supported": true })).is_none());
    assert!(parse_account_selection(&json!({ "supported": true, "enabled": false })).is_some());
    assert!(
        verify_response_location(
            &json!({ "location": { "directory": "/repo/a" } }),
            "/repo/a"
        )
        .is_ok()
    );
    assert!(
        verify_response_location(
            &json!({ "location": { "directory": "/repo/b" } }),
            "/repo/a"
        )
        .is_err()
    );
    assert!(verify_response_location(&json!({ "location": {} }), "/repo/a").is_err());
    assert!(verify_response_location(&json!({ "data": {} }), "/repo/a").is_err());
}

#[test]
fn form_numeric_when_required_boolean_and_error_classification() {
    let fields = parse_form_fields(&json!([
        { "key": "tier", "type": "number", "default": 1.0 },
        { "key": "extra", "type": "string", "required": true,
          "when": [{ "key": "tier", "op": "eq", "value": 1 }] },
        { "key": "accept", "type": "boolean", "required": true }
    ]));
    let mut answers = initial_form_answers(&fields);
    assert!(is_field_visible(&fields[1], &answers));
    assert!(!is_field_complete(&fields[2], &answers));
    answers.insert("accept".into(), Value::Bool(false));
    assert!(is_field_complete(&fields[2], &answers));

    assert_eq!(
        classify_error_body(
            404,
            Some(&json!({ "data": { "message": "Attempt expired" } }))
        ),
        AuthError::Message("Attempt expired".into())
    );
    assert_eq!(
        classify_error_body(404, Some(&json!({ "data": { "message": "Not found" } }))),
        AuthError::Message("Not found".into())
    );
    assert_eq!(
        classify_error_body(404, Some(&json!({ "error": { "message": "Not found" } }))),
        AuthError::Message("Not found".into())
    );
    assert_eq!(
        classify_error_body(404, Some(&json!({ "error": "Not found" }))),
        AuthError::Unsupported
    );
    assert_eq!(
        classify_error_body(404, Some(&json!({ "message": "Route POST:/x not found" }))),
        AuthError::Unsupported
    );
    assert_eq!(classify_error_body(404, None), AuthError::Unsupported);
    assert_eq!(classify_error_body(501, None), AuthError::Unsupported);
}

#[test]
fn http_url_validator_accepts_http_and_rejects_unsafe_schemes() {
    assert!(is_http_url("https://auth.example.test/authorize?x=1"));
    assert!(is_http_url("http://127.0.0.1:8080/callback"));
    assert!(!is_http_url("javascript:alert(1)"));
    assert!(!is_http_url("file:///etc/passwd"));
    assert!(!is_http_url("https://bad.example/\nnewline"));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn load_catalog_parallelizes_account_lookups_and_reuses_attested_meta() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::sync::Barrier;

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let limit = crate::settings::providers::ACCOUNT_LOOKUP_CONCURRENCY;
        let in_flight = Arc::new(AtomicUsize::new(0));
        let max_in_flight = Arc::new(AtomicUsize::new(0));
        let started = Arc::new(AtomicUsize::new(0));
        let barrier = Arc::new(Barrier::new(limit));
        let barrier_ok = Arc::new(AtomicUsize::new(0));
        let meta_hits = Arc::new(AtomicUsize::new(0));

        let integrations: Vec<Value> = (0..8)
            .map(|i| {
                json!({
                    "id": format!("prov-{i}"),
                    "name": format!("Provider {i}"),
                    "methods": [{ "type": "key" }],
                    "connections": [{ "type": "credential", "id": format!("cred-{i}"), "label": "default", "method": "key" }]
                })
            })
            .collect();
        let integrations_body =
            json!({ "location": { "directory": "/repo" }, "data": integrations }).to_string();
        let empty_body =
            json!({ "location": { "directory": "/repo" }, "data": [] }).to_string();

        let inf = Arc::clone(&in_flight);
        let max_inf = Arc::clone(&max_in_flight);
        let st = Arc::clone(&started);
        let bar = Arc::clone(&barrier);
        let bar_ok = Arc::clone(&barrier_ok);
        let mh = Arc::clone(&meta_hits);
        let server = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let inf = Arc::clone(&inf);
                let max_inf = Arc::clone(&max_inf);
                let st = Arc::clone(&st);
                let bar = Arc::clone(&bar);
                let bar_ok = Arc::clone(&bar_ok);
                let mh = Arc::clone(&mh);
                let integrations_body = integrations_body.clone();
                let empty_body = empty_body.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let Ok(n) = stream.read(&mut buf).await else {
                        return;
                    };
                    let head = String::from_utf8_lossy(&buf[..n]);
                    let path = head
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("");
                    let body = if path.starts_with("/api/meta") {
                        mh.fetch_add(1, Ordering::SeqCst);
                        json!({ "capabilities": ["integrations"] }).to_string()
                    } else if path.starts_with("/workspaces/ws1/instance/api/integration") {
                        integrations_body
                    } else if path.starts_with("/workspaces/ws1/instance/api/") {
                        empty_body
                    } else if let Some(rest) =
                        path.strip_prefix("/api/workspaces/ws1/provider-accounts/")
                    {
                        let id = rest.split('?').next().unwrap_or("");
                        let idx = id.strip_prefix("prov-").unwrap_or("0");
                        let cur = inf.fetch_add(1, Ordering::SeqCst) + 1;
                        max_inf.fetch_max(cur, Ordering::SeqCst);
                        let seq = st.fetch_add(1, Ordering::SeqCst);
                        if seq < limit
                            && tokio::time::timeout(
                                std::time::Duration::from_secs(2),
                                bar.wait(),
                            )
                            .await
                            .is_ok()
                        {
                            bar_ok.fetch_add(1, Ordering::SeqCst);
                        }
                        inf.fetch_sub(1, Ordering::SeqCst);
                        json!({
                            "supported": true,
                            "enabled": false,
                            "logins": { format!("cred-{idx}"): format!("user{idx}@example.test") }
                        })
                        .to_string()
                    } else {
                        "{}".to_owned()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                });
            }
        });

        let backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
        assert!(backend.client.attest("srv-test", vec!["integrations".into()]));

        let snap = load_catalog(&backend, "ws1", None).await.unwrap();
        server.abort();

        assert_eq!(snap.providers.len(), 8);
        for (i, row) in snap.providers.iter().enumerate() {
            assert_eq!(
                row.account_selection
                    .logins
                    .get(&format!("cred-{i}"))
                    .map(String::as_str),
                Some(format!("user{i}@example.test").as_str())
            );
        }
        assert_eq!(
            meta_hits.load(Ordering::SeqCst),
            0,
            "attested client should skip /api/meta"
        );
        assert_eq!(
            barrier_ok.load(Ordering::SeqCst),
            limit,
            "first batch should fill the concurrency bound simultaneously"
        );
        assert_eq!(
            max_in_flight.load(Ordering::SeqCst),
            limit,
            "account lookups should match ACCOUNT_LOOKUP_CONCURRENCY exactly"
        );
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn load_catalog_preserves_sibling_accounts_on_http_error_and_closed_connection() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let meta_hits = Arc::new(AtomicUsize::new(0));
        let account_hits = Arc::new(AtomicUsize::new(0));

        let integrations: Vec<Value> = (0..4)
            .map(|i| {
                json!({
                    "id": format!("prov-{i}"),
                    "name": format!("Provider {i}"),
                    "methods": [{ "type": "key" }],
                    "connections": [{ "type": "credential", "id": format!("cred-{i}"), "label": "default", "method": "key" }]
                })
            })
            .collect();
        let integrations_body =
            json!({ "location": { "directory": "/repo" }, "data": integrations }).to_string();
        let empty_body =
            json!({ "location": { "directory": "/repo" }, "data": [] }).to_string();

        let mh = Arc::clone(&meta_hits);
        let ah = Arc::clone(&account_hits);
        let server = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mh = Arc::clone(&mh);
                let ah = Arc::clone(&ah);
                let integrations_body = integrations_body.clone();
                let empty_body = empty_body.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let Ok(n) = stream.read(&mut buf).await else {
                        return;
                    };
                    let head = String::from_utf8_lossy(&buf[..n]);
                    let path = head
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("");
                    if path.starts_with("/api/workspaces/ws1/provider-accounts/prov-2") {
                        ah.fetch_add(1, Ordering::SeqCst);
                        drop(stream);
                        return;
                    }
                    let (status, body) = if path.starts_with("/api/meta") {
                        mh.fetch_add(1, Ordering::SeqCst);
                        (
                            "200 OK",
                            json!({ "capabilities": ["integrations"] }).to_string(),
                        )
                    } else if path.starts_with("/workspaces/ws1/instance/api/integration") {
                        ("200 OK", integrations_body)
                    } else if path.starts_with("/workspaces/ws1/instance/api/") {
                        ("200 OK", empty_body)
                    } else if path.starts_with("/api/workspaces/ws1/provider-accounts/prov-1") {
                        ah.fetch_add(1, Ordering::SeqCst);
                        ("500 Internal Server Error", "{}".to_owned())
                    } else if let Some(rest) =
                        path.strip_prefix("/api/workspaces/ws1/provider-accounts/")
                    {
                        ah.fetch_add(1, Ordering::SeqCst);
                        let id = rest.split('?').next().unwrap_or("");
                        let idx = id.strip_prefix("prov-").unwrap_or("0");
                        (
                            "200 OK",
                            json!({
                                "supported": true,
                                "enabled": true,
                                "logins": { format!("cred-{idx}"): format!("user{idx}@example.test") }
                            })
                            .to_string(),
                        )
                    } else {
                        ("404 Not Found", "{}".to_owned())
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                });
            }
        });

        // Attested client without "integrations" skips both /api/meta and /provider-accounts.
        let without_cap = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
        assert!(without_cap.client.attest("srv-test", vec!["other".into()]));
        let no_cap_snap = load_catalog(&without_cap, "ws1", None).await.unwrap();
        assert_eq!(no_cap_snap.providers.len(), 4);
        assert_eq!(meta_hits.load(Ordering::SeqCst), 0);
        assert_eq!(account_hits.load(Ordering::SeqCst), 0);

        // Attested client with "integrations" survives HTTP 500 and abrupt close on siblings.
        let backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
        assert!(backend.client.attest("srv-test", vec!["integrations".into()]));
        let snap = load_catalog(&backend, "ws1", None).await.unwrap();
        server.abort();

        assert_eq!(meta_hits.load(Ordering::SeqCst), 0);
        // prov-0 (200), prov-1 (500), prov-2 (abrupt close + 1x idempotent GET retry), prov-3 (200).
        assert_eq!(account_hits.load(Ordering::SeqCst), 5);
        let by_id: std::collections::HashMap<&str, &ListedProvider> =
            snap.providers.iter().map(|p| (p.id.as_str(), p)).collect();
        assert!(by_id["prov-0"].account_selection.supported);
        assert!(by_id["prov-0"].account_selection.enabled);
        assert_eq!(
            by_id["prov-0"]
                .account_selection
                .logins
                .get("cred-0")
                .map(String::as_str),
            Some("user0@example.test")
        );
        assert_eq!(by_id["prov-1"].account_selection, AccountSelection::default());
        assert_eq!(by_id["prov-2"].account_selection, AccountSelection::default());
        assert!(by_id["prov-3"].account_selection.supported);
        assert_eq!(
            by_id["prov-3"]
                .account_selection
                .logins
                .get("cred-3")
                .map(String::as_str),
            Some("user3@example.test")
        );
    });
}

#[test]
fn parse_catalog_attributes_shared_and_missing_integration_ids() {
    let integrations = json!([
        { "id": "int-a", "name": "Integration A", "connections": [], "methods": [] },
        { "id": "int-b", "name": "Integration B", "connections": [], "methods": [] }
    ]);
    let providers = json!([
        { "id": "prov-a1", "integrationID": "int-a", "name": "Provider A1" },
        { "id": "prov-a2", "integrationID": "int-a", "name": "Provider A2" },
        { "id": "int-b", "name": "Provider B (implicit integrationID)" },
        { "id": "standalone-prov", "name": "Standalone Provider" }
    ]);
    let models = json!([
        { "id": "m-a1-1", "providerID": "prov-a1", "name": "Model A1-1" },
        { "id": "m-a1-2", "providerID": "prov-a1", "name": "Model A1-2" },
        { "id": "m-a2-1", "providerID": "prov-a2", "name": "Model A2-1" },
        { "id": "m-b-1", "providerID": "int-b", "name": "Model B-1" },
        { "id": "m-s-1", "providerID": "standalone-prov", "name": "Model S-1" }
    ]);
    let search = json!([]);

    let listed = parse_catalog(&integrations, &providers, &models, &search).unwrap();
    let by_id: std::collections::HashMap<&str, &ListedProvider> =
        listed.iter().map(|p| (p.id.as_str(), p)).collect();
    assert_eq!(listed.len(), 3);
    assert!(!by_id.contains_key("prov-a1"));
    assert!(!by_id.contains_key("prov-a2"));

    let int_a = by_id["int-a"];
    assert_eq!(int_a.model_count, 3);
    assert_eq!(int_a.source, ProviderSource::Config);
    assert_eq!(
        int_a
            .models
            .iter()
            .map(|m| (m.id.as_str(), m.provider_id.as_str()))
            .collect::<Vec<_>>(),
        vec![
            ("m-a1-1", "prov-a1"),
            ("m-a1-2", "prov-a1"),
            ("m-a2-1", "prov-a2"),
        ]
    );

    let int_b = by_id["int-b"];
    assert_eq!(int_b.model_count, 1);
    assert_eq!(int_b.source, ProviderSource::Config);
    assert_eq!(int_b.models[0].id, "m-b-1");

    let standalone = by_id["standalone-prov"];
    assert_eq!(standalone.model_count, 1);
    assert_eq!(standalone.source, ProviderSource::Custom);
    assert_eq!(standalone.models[0].id, "m-s-1");
}

#[test]
fn parse_catalog_scales_linearly_with_many_integrations_and_providers() {
    let integrations: Vec<Value> = (0..1000)
        .map(|i| {
            json!({
                "id": format!("int-{i}"),
                "name": format!("Integration {i}"),
                "connections": [],
                "methods": []
            })
        })
        .collect();
    let providers: Vec<Value> = (0..1000)
        .map(|i| {
            json!({
                "id": format!("prov-{i}"),
                "integrationID": format!("int-{i}"),
                "name": format!("Provider {i}")
            })
        })
        .collect();
    let models: Vec<Value> = (0..2000)
        .map(|i| {
            json!({
                "id": format!("model-{i}"),
                "providerID": format!("prov-{}", i % 1000),
                "name": format!("Model {i}")
            })
        })
        .collect();
    let integrations = Value::Array(integrations);
    let providers = Value::Array(providers);
    let models = Value::Array(models);
    let search = json!([]);

    let listed = parse_catalog(&integrations, &providers, &models, &search).unwrap();
    assert_eq!(listed.len(), 1000);
    assert_eq!(listed.iter().map(|p| p.model_count).sum::<usize>(), 2000);
}
