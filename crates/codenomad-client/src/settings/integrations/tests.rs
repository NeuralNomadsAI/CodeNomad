use super::{
    BindingState, IntegrationError, change_event, install_host, is_integration_refresh_event, load,
    parse::parse_hosts, parse_binding, valid_docs_url,
};
use crate::backend::Backend;
use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

#[test]
fn docs_url_only_accepts_canonical_integration_pages() {
    assert!(valid_docs_url(
        "https://github.com/NeuralNomadsAI/opencode-integrations/tree/main/integrations/blender",
        "blender"
    ));
    assert!(valid_docs_url(
        "https://github.com/NeuralNomadsAI/opencode-integrations/blob/main/integrations/blender/plugin/README.md",
        "blender"
    ));
    assert!(!valid_docs_url(
        "https://github.com/NeuralNomadsAI/opencode-integrations/blob/main/integrations/blender",
        "blender"
    ));
    assert!(!valid_docs_url(
        "https://github.com/NeuralNomadsAI/opencode-integrations/tree/main/integrations/godot",
        "blender"
    ));
    assert!(!valid_docs_url(
        "https://github.com/NeuralNomadsAI/opencode-integrations/tree/main/integrations/blender?ref=1",
        "blender"
    ));
    assert!(!valid_docs_url("javascript:alert(1)", "blender"));
}

#[test]
fn binding_parser_fails_closed_on_extra_keys_or_bad_labels() {
    assert_eq!(
        parse_binding(&json!({ "state": "none" })),
        BindingState::None
    );
    assert_eq!(
        parse_binding(&json!({ "state": "unknown" })),
        BindingState::Unknown
    );
    assert_eq!(
        parse_binding(&json!({ "state": "attached", "label": "scene.blend" })),
        BindingState::Attached("scene.blend".into())
    );
    assert_eq!(
        parse_binding(&json!({ "state": "attached", "label": "a/b.blend" })),
        BindingState::Unknown
    );
    assert_eq!(
        parse_binding(&json!({ "state": "attached", "label": "scene.blend", "extra": 1 })),
        BindingState::Unknown
    );
    assert_eq!(
        parse_binding(&json!({ "state": "none", "extra": 1 })),
        BindingState::Unknown
    );
}

#[test]
fn refresh_event_matcher_tracks_rpc_config_and_session_events() {
    assert!(is_integration_refresh_event(
        "rpc.neuralnomads.blender.status_changed"
    ));
    assert!(is_integration_refresh_event(
        "rpc.neuralnomads.blender.hosts_changed"
    ));
    assert!(is_integration_refresh_event("plugin.updated"));
    assert!(is_integration_refresh_event("config.updated"));
    assert!(!is_integration_refresh_event(
        "rpc.neuralnomads.blender.other"
    ));
    assert!(!is_integration_refresh_event(
        "rpc.other.blender.status_changed"
    ));
    assert_eq!(
        change_event(&json!({
            "type": "instance.event",
            "instanceId": "ws-1",
            "event": { "type": "rpc.neuralnomads.blender.hosts_changed" }
        })),
        Some(("ws-1", None))
    );
    assert_eq!(
        change_event(&json!({
            "type": "instance.event",
            "instanceId": "ws-1",
            "event": { "type": "session.moved", "data": { "sessionID": "ses_1" } }
        })),
        Some(("ws-1", Some("ses_1")))
    );
    assert_eq!(
        change_event(&json!({
            "type": "instance.eventStatus",
            "instanceId": "ws-1",
            "status": "connected"
        })),
        Some(("ws-1", None))
    );
}

#[test]
fn hosts_parser_ignores_transport_fields_and_rejects_bad_offers() {
    let offers = parse_hosts(&json!({
        "offers": [{
            "offerID": "offer_123456",
            "label": "Blender — scene.blend",
            "document": "scene.blend",
            "appVersion": "4.3",
            "protocol": "ok",
            "token": "secret",
            "port": 9999
        }]
    }))
    .unwrap();
    assert_eq!(offers.len(), 1);
    assert_eq!(offers[0].offer_id, "offer_123456");
    assert_eq!(offers[0].document.as_deref(), Some("scene.blend"));
    assert!(offers[0].protocol_ok);
    assert!(
        parse_hosts(&json!({
            "offers": [{ "offerID": "short", "label": "ok", "protocol": "ok" }]
        }))
        .is_err()
    );
}

fn block_on<F: std::future::Future<Output = ()>>(future: F) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future);
}

#[test]
fn server_404_and_501_degrade_to_route_unsupported() {
    block_on(async {
        for reply in [
            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: 21\r\n\r\n{\"error\":\"Not found\"}",
            "HTTP/1.1 501 Not Implemented\r\nContent-Length: 0\r\n\r\n",
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}/", listener.local_addr().unwrap());
            let server = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf).await;
                stream.write_all(reply.as_bytes()).await.unwrap();
            });
            let backend = Backend::unauthenticated(&base).unwrap();
            assert_eq!(
                load(&backend, "ws-1", "/repo").await,
                Err(IntegrationError::RouteUnsupported)
            );
            server.await.unwrap();
        }
    });
}

#[test]
fn business_error_code_is_preserved_over_404_and_409() {
    block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf).await;
            let body = r#"{"error":"Integration attachment unsupported","code":"unsupported"}"#;
            let response = format!(
                "HTTP/1.1 409 Conflict\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        });
        let backend = Backend::unauthenticated(&base).unwrap();
        assert_eq!(
            install_host(&backend, "ws-1", "/repo", "blender").await,
            Err(IntegrationError::Code("unsupported".into()))
        );
        server.await.unwrap();
    });
}
