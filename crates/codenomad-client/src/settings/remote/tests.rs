use super::*;

#[test]
fn direct_links_are_bound_to_the_advertised_origin_and_exact_path() {
    let origin = origin("https://example.test:444").unwrap();
    for (base, expected) in [
        ("https://example.test:444/remote-pair", true),
        ("https://other.test:444/remote-pair", false),
        ("https://example.test:444/login", false),
        ("https://user@example.test:444/remote-pair", false),
        ("https://example.test:444/remote-pair?next=/", false),
    ] {
        let reply = json!({"url":format!("{base}#abcdefghijklmnopqrstuv"),"expiresAt":"2026-11-23T14:00:00Z"});
        assert_eq!(pairing_result(&reply, &origin).is_ok(), expected);
    }
    let pinned = format!(
        "https://example.test:444/remote-pair#abcdefghijklmnopqrstuv&tlsPin={}",
        "ab".repeat(32)
    );
    let result = pairing_result(
        &json!({"url":pinned,"expiresAt":"2026-11-23T14:00:00Z"}),
        &origin,
    )
    .unwrap();
    assert_eq!(result.url, pinned);
    assert!(!device_id(
        "../devices/00000000-0000-0000-0000-000000000000"
    ));
}

#[test]
fn status_and_direct_meta_sanitize_fields_and_split_addresses() {
    let status = json!({
        "manageable": true,
        "enabled": true,
        "startsOnLaunch": true,
        "previews": true,
        "state": "connected",
        "pairedDevices": 2,
        "remoteUrl": "https://codenomad-abc.opentunnel.xyz",
        "directOrigins": ["https://lan.test:9898", "http://insecure.test"],
        "error": "line1\nline2",
    });
    let parsed = parse_status(status, None).unwrap();
    assert_eq!(parsed.state, TunnelState::Connected);
    assert_eq!(
        parsed.remote_url.as_deref(),
        Some("https://codenomad-abc.opentunnel.xyz")
    );
    assert_eq!(parsed.direct_origins, ["https://lan.test:9898"]);
    assert_eq!(parsed.error.as_deref(), Some("line1line2"));

    let status = json!({
        "manageable": true,
        "disabledByAdministrator": true,
        "directOrigins": ["https://lan.test:9898"],
    });
    let disabled = parse_status(status, None).unwrap();
    assert!(disabled.direct_origins.is_empty());

    let meta = parse_direct_access_meta(&json!({
        "listeningMode": "all",
        "listeningLocked": true,
        "localRequest": true,
        "host": "0.0.0.0",
        "localUrl": "http://127.0.0.1:9898/path?x=1",
        "addresses": [
            {"ip": "127.0.0.1", "family": "ipv4", "scope": "loopback", "remoteUrl": "https://127.0.0.1:9899"},
            {"ip": "192.168.1.10", "family": "ipv4", "scope": "external", "remoteUrl": "https://192.168.1.10:9899"},
            {"ip": "10.0.0.5", "family": "ipv4", "scope": "internal", "remoteUrl": "https://10.0.0.5:9899"},
            {"ip": "bad", "family": "ipv4", "scope": "external", "remoteUrl": "javascript:alert(1)"}
        ]
    }));
    assert_eq!(meta.listening_mode, ListeningMode::All);
    assert!(meta.listening_locked);
    assert_eq!(meta.local_url.as_deref(), Some("http://127.0.0.1:9898"));
    let (rec, hidden) = split_remote_addresses(&meta.addresses);
    assert_eq!(rec.unwrap().ip, "192.168.1.10");
    assert_eq!(hidden.len(), 1);
    assert_eq!(hidden[0].ip, "10.0.0.5");
}

#[test]
fn listening_mode_and_error_body_parsing_reject_malformed_payloads() {
    assert!(matches_listening_mode(&json!({}), "local"));
    assert!(matches_listening_mode(
        &json!({"listeningMode": null}),
        "local"
    ));
    assert!(matches_listening_mode(
        &json!({"listeningMode": "all"}),
        "all"
    ));
    assert!(!matches_listening_mode(
        &json!({"listeningMode": 42}),
        "local"
    ));

    assert_eq!(parse_direct_https_port(""), Ok(None));
    assert_eq!(parse_direct_https_port("   "), Ok(None));
    assert_eq!(parse_direct_https_port("9898"), Ok(None));
    assert!(
        parse_direct_access_meta(&json!({"remotePort": 9898}))
            .remote_port
            .is_none()
    );
    assert_eq!(parse_direct_https_port("1024"), Ok(Some(1024)));
    assert_eq!(parse_direct_https_port(" 8443 "), Ok(Some(8443)));
    assert_eq!(parse_direct_https_port("65535"), Ok(Some(65535)));
    for bad in ["0", "443", "1023", "65536", "-1", "+8443", "8443.0", "abc"] {
        assert_eq!(parse_direct_https_port(bad), Err(()), "bad port: {bad}");
    }
    assert!(matches_https_port(&json!({}), None));
    assert!(matches_https_port(&json!({"httpsPort": null}), None));
    assert!(matches_https_port(&json!({"httpsPort": 8443}), Some(8443)));
    assert!(!matches_https_port(&json!({"httpsPort": 9443}), Some(8443)));
    assert!(!matches_https_port(&json!({"httpsPort": 8443}), None));

    let fallback_meta = parse_direct_access_meta(&json!({
        "remotePort": 54321,
        "remotePortLocked": true,
        "remotePortFallbackFrom": 8443,
    }));
    assert_eq!(fallback_meta.remote_port, Some(54321));
    assert!(fallback_meta.remote_port_locked);
    assert_eq!(fallback_meta.remote_port_fallback_from, Some(8443));

    assert_eq!(
        parse_error_message(Some("application/json"), r#"{"error":"Locked by CLI"}"#),
        Some("Locked by CLI".into())
    );
    assert_eq!(
        parse_error_message(
            Some("application/problem+json"),
            r#"{"message":"Policy active"}"#
        ),
        Some("Policy active".into())
    );
    assert_eq!(
        parse_error_message(Some("application/json"), r#"{"detail":"unexpected"}"#),
        None
    );
    assert_eq!(
        parse_error_message(Some("text/html"), r#"{"error":"disguised"}"#),
        None
    );
    assert_eq!(
        parse_error_message(Some("text/html"), "<html>502 Bad Gateway</html>"),
        None
    );
    assert_eq!(
        parse_error_message(Some("text/plain"), "<html>502 Bad Gateway</html>"),
        None
    );
    assert_eq!(
        parse_error_message(Some("text/plain"), r#"{"error":"truncated"#),
        None
    );
    assert_eq!(
        parse_error_message(Some("text/plain"), r#"["json","array"]"#),
        None
    );
    assert_eq!(
        parse_error_message(Some("text/plain"), "[Policy] Listening is locked"),
        Some("[Policy] Listening is locked".into())
    );
    assert_eq!(
        parse_error_message(Some("text/plain"), "Plain server error"),
        Some("Plain server error".into())
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn error_stream_enforces_complete_body_and_exact_size_limit() {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let cases = [
                // Exact MAX_ERROR_BYTES text/plain body succeeds.
                format!(
                    "HTTP/1.1 500 Internal Server Error\r\nContent-Type: text/plain\r\nContent-Length: {MAX_ERROR_BYTES}\r\nConnection: close\r\n\r\n{}",
                    "x".repeat(MAX_ERROR_BYTES)
                ),
                // One byte over MAX_ERROR_BYTES is rejected.
                format!(
                    "HTTP/1.1 500 Internal Server Error\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    MAX_ERROR_BYTES + 1,
                    "y".repeat(MAX_ERROR_BYTES + 1)
                ),
                // Truncated HTTP stream (declared Content-Length larger than sent bytes) is rejected.
                "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: 100\r\nConnection: close\r\n\r\n{\"error\":\"ok\"}".to_owned(),
            ];
            for response in cases {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut req = [0u8; 1024];
                let _ = stream.read(&mut req).await;
                let _ = stream.write_all(response.as_bytes()).await;
                let _ = stream.shutdown().await;
            }
        });

        let client = reqwest::Client::new();
        let url = format!("http://{addr}/");
        let exact = check_response(client.get(&url).send().await.unwrap()).await;
        assert!(matches!(exact, Err(Error::Server(ref msg)) if msg.len() == MAX_ERROR_CHARS));

        let oversized = check_response(client.get(&url).send().await.unwrap()).await;
        assert!(matches!(oversized, Err(Error::Transport)));

        let truncated = check_response(client.get(&url).send().await.unwrap()).await;
        assert!(matches!(truncated, Err(Error::Transport)));
    });
}
