use std::{
    fs,
    sync::{Arc, Mutex},
};

use axum::{
    Extension,
    extract::State,
    http::{StatusCode as Status, header},
    middleware::from_fn_with_state,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::super::{images, websearch};
use super::{Harness, TempDir, both_capabilities, contract_with, encode_q};
use crate::auth;

#[test]
fn pure_contracts_match_typescript_capabilities_selection_and_validation() {
    assert_eq!(
        images::capability(&contract_with(both_capabilities())),
        images::Capability { generation: true, media_storage: true }
    );
    assert_eq!(
        images::capability(&contract_with(json!({ "media_blob": { "type": "boolean" } }))),
        images::Capability { generation: false, media_storage: true }
    );
    assert_eq!(images::capability(&json!({})), images::Capability { generation: false, media_storage: false });

    assert_eq!(images::generation_selection_json(Some(&json!(false))), json!(false));
    for v in [None, Some(json!(true)), Some(json!(null)), Some(json!("x")), Some(json!([])), Some(json!(1))] {
        assert_eq!(images::generation_selection_json(v.as_ref()), json!(true));
    }
    assert_eq!(images::generation_selection_json(Some(&json!({}))), json!(true));
    assert_eq!(
        images::generation_selection_json(Some(&json!({ "model": "openai/gpt-image-2" }))),
        json!("openai/gpt-image-2")
    );
    assert_eq!(
        images::generation_selection_json(Some(&json!({
            "model": { "providerID": "google", "model": "imagen", "variant": "hd" }
        }))),
        json!("google/imagen#hd")
    );
    assert_eq!(images::generation_selection_json(Some(&json!({ "model": "not a ref" }))), json!(true));

    assert!(images::is_image_model_ref("openai/gpt-image-2"));
    assert!(images::is_image_model_ref("google/imagen#hd"));
    assert!(images::is_image_model_ref("a/b/c#v1"));
    for bad in ["no-slash", "/model", "prov/", "a#b/c", "a/b#", "a/#v", "a/b#c#d"] {
        assert!(!images::is_image_model_ref(bad), "should reject {bad}");
    }

    // UTF-16 length boundaries: 128 astral chars = 256 UTF-16 units (ok), 129 = 258 (rejected).
    let astral_256 = "😀".repeat(128);
    let astral_258 = "😀".repeat(129);
    assert!(
        websearch::parse_mutation(&json!({
            "location": { "directory": "/owned" },
            "scope": "global",
            "provider": astral_256
        }))
        .is_some()
    );
    assert!(
        websearch::parse_mutation(&json!({
            "location": { "directory": "/owned" },
            "scope": "global",
            "provider": astral_258
        }))
        .is_none()
    );
    for bad_provider in [json!(""), json!("a\0b"), json!("a\nb"), json!("a\x7fb"), json!(true), json!(123)] {
        assert!(
            websearch::parse_mutation(&json!({
                "location": { "directory": "/owned" },
                "scope": "global",
                "provider": bad_provider
            }))
            .is_none(),
            "should reject provider {bad_provider}"
        );
    }

    assert_eq!(super::super::query_directory(Some("directory=%20C%3A%5Cx%20")), Some("C:\\x".into()));
    for bad in [
        None,
        Some(""),
        Some("directory="),
        Some("directory=%20"),
        Some("directory=a&directory=b"),
        Some("directory=a&x=1"),
    ] {
        assert_eq!(super::super::query_directory(bad), None, "{bad:?}");
    }
}

#[tokio::test]
async fn remote_control_origin_csrf_method_and_local_auth_guards() {
    let h = Harness::new(true).await;
    fs::write(&h.global_file, "{}").unwrap();
    fs::write(&h.project_file, "{}").unwrap();
    let project = h.project_str();

    // 1. Local unauthenticated GET/PUT -> 401.
    for suffix in ["/websearch-settings", "/image-settings"] {
        let r = h.client.get(format!("{}?directory={}", h.url(suffix), encode_q(&project))).send().await.unwrap();
        assert_eq!(r.status(), Status::UNAUTHORIZED);
    }

    // 2. Pair a browser device over direct HTTPS and exercise `auth::remote::admit`.
    let origin = "https://192.168.1.30:4443";
    let host = "192.168.1.30:4443";
    let issued =
        auth::devices::issue(State(h.app.clone()), axum::body::Bytes::from(format!(r#"{{"origin":"{origin}"}}"#)))
            .await;
    assert_eq!(issued.status(), Status::OK);
    let link: Value = serde_json::from_slice(&axum::body::to_bytes(issued.into_body(), 4096).await.unwrap()).unwrap();
    let code = link["url"].as_str().unwrap().strip_prefix(&format!("{origin}/remote-pair#")).unwrap().to_owned();

    let channel = auth::tls::Channel {
        origin: origin.to_owned(),
        origins: Arc::from(vec![origin.to_owned()]),
        ingress: false,
        socket: CancellationToken::new(),
        principal: Arc::new(Mutex::new(None)),
    };
    let remote_router = super::super::routes()
        .merge(auth::remote_routes())
        .layer(from_fn_with_state((h.app.clone(), None), auth::remote::admit))
        .layer(Extension(channel))
        .with_state(h.app.clone());
    let remote_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let remote_base = format!("http://{}", remote_listener.local_addr().unwrap());
    let remote_task = tokio::spawn(async move {
        axum::serve(remote_listener, remote_router).await.unwrap();
    });

    let paired = h
        .client
        .post(format!("{remote_base}/api/remote-control/pair"))
        .header(header::HOST, host)
        .header(header::ORIGIN, origin)
        .json(&json!({ "code": code }))
        .send()
        .await
        .unwrap();
    assert_eq!(paired.status(), Status::OK);
    let cookie = paired.headers()[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().to_owned();
    let remote_url = |suffix: &str| format!("{remote_base}/api/workspaces/{}{suffix}", h.workspace_id);

    // 3. Admitted GET + PUT on both routes with matching Origin and paired cookie.
    let ws_get = h
        .client
        .get(format!("{}?directory={}", remote_url("/websearch-settings"), encode_q(&project)))
        .header(header::HOST, host)
        .header(header::ORIGIN, origin)
        .header(header::COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(ws_get.status(), Status::OK);

    let ws_put = h
        .client
        .put(remote_url("/websearch-settings"))
        .header(header::HOST, host)
        .header(header::ORIGIN, origin)
        .header(header::COOKIE, &cookie)
        .json(&json!({ "location": { "directory": project }, "scope": "project", "provider": "exa" }))
        .send()
        .await
        .unwrap();
    assert_eq!(ws_put.status(), Status::NO_CONTENT);

    let img_get = h
        .client
        .get(format!("{}?directory={}", remote_url("/image-settings"), encode_q(&project)))
        .header(header::HOST, host)
        .header(header::ORIGIN, origin)
        .header(header::COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(img_get.status(), Status::OK);

    let img_put = h
        .client
        .put(remote_url("/image-settings"))
        .header(header::HOST, host)
        .header(header::ORIGIN, origin)
        .header(header::COOKIE, &cookie)
        .json(&json!({ "location": { "directory": project }, "mediaStorage": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(img_put.status(), Status::NO_CONTENT);

    // 4. Missing or foreign Origin on PUT -> 403 CSRF rejection.
    for (suffix, body) in [
        ("/websearch-settings", json!({ "location": { "directory": project }, "scope": "project", "provider": null })),
        ("/image-settings", json!({ "location": { "directory": project }, "mediaStorage": false })),
    ] {
        for bad_origin in [None, Some("https://evil.example")] {
            let mut req =
                h.client.put(remote_url(suffix)).header(header::HOST, host).header(header::COOKIE, &cookie).json(&body);
            if let Some(o) = bad_origin {
                req = req.header(header::ORIGIN, o);
            }
            let r = req.send().await.unwrap();
            assert_eq!(r.status(), Status::FORBIDDEN);
        }
    }

    // 5. Unsupported HTTP methods (POST/DELETE) -> 404 from remote catalog.
    for suffix in ["/websearch-settings", "/image-settings"] {
        let post_r = h
            .client
            .post(remote_url(suffix))
            .header(header::HOST, host)
            .header(header::ORIGIN, origin)
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(post_r.status(), Status::NOT_FOUND);
        let del_r = h
            .client
            .delete(remote_url(suffix))
            .header(header::HOST, host)
            .header(header::ORIGIN, origin)
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(del_r.status(), Status::NOT_FOUND);
    }

    // 6. Unpaired remote GET -> 401.
    let unauth = h
        .client
        .get(format!("{}?directory={}", remote_url("/image-settings"), encode_q(&project)))
        .header(header::HOST, host)
        .header(header::ORIGIN, origin)
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), Status::UNAUTHORIZED);

    remote_task.abort();
}

#[test]
fn meta_declares_websearch_and_image_settings_capabilities() {
    let dir = TempDir::new("cn-meta-caps");
    let doc = crate::meta::document(Some(Uuid::new_v4()), 3000, &dir.0, None, json!({}), false).unwrap();
    let caps: Vec<&str> = doc["capabilities"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(caps.contains(&"websearch-settings"));
    assert!(caps.contains(&"image-settings"));
}
