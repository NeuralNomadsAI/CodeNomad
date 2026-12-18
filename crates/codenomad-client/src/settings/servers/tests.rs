use super::*;
use serde_json::json;

#[test]
fn malformed_and_refused_pairing_links_have_distinct_messages() {
    assert_eq!(
        ServerError::from_code(Some("pairing_link_invalid")).error_key(),
        "remoteBrowse.pairingLinkInvalid"
    );
    assert_eq!(
        ServerError::from_code(Some("pairing_expired")).error_key(),
        "remoteBrowse.pairingExpired"
    );
}

#[test]
fn a_pinned_link_round_trips_as_a_profile_without_its_code() {
    let pin = "f1".repeat(32);
    let entry = format!("https://100.64.1.2:9898/remote-pair#one-use&tlsPin={pin}");
    let Some(CodeNomadLink::Pairing {
        base_url,
        entry_url,
        tls_pin,
    }) = classify_link(&entry)
    else {
        panic!("expected pinned pairing link");
    };
    assert_eq!(entry_url, entry);
    let profile = RemoteServerProfile {
        id: "pinned".into(),
        name: "LAN".into(),
        base_url,
        skip_tls_verify: false,
        tls_pin,
        ssh: None,
        extra: Default::default(),
    };
    let mut stored = json!({"remoteServers":[profile]});
    assert_eq!(stored["remoteServers"][0]["tlsPin"], pin);
    assert!(!stored.to_string().contains("one-use"));
    assert_eq!(parse_profiles(&stored), [profile.clone()]);
    stored["remoteServers"][0]["tlsPin"] = json!("invalid");
    assert!(parse_profiles(&stored).is_empty());
    stored["remoteServers"][0]
        .as_object_mut()
        .unwrap()
        .remove("tlsPin");
    assert!(!same_destination(&profile, &parse_profiles(&stored)[0]));
}

#[test]
fn link_classification_and_credentials_match_solid() {
    assert!(carries_credentials("https://user:pass@example.com"));
    assert!(!carries_credentials("https://example.com/@path"));
    assert_eq!(
        classify_link("https://remote.example.com:9899/"),
        Some(CodeNomadLink::Address {
            base_url: "https://remote.example.com:9899".into()
        })
    );
    assert_eq!(
        classify_link("https://remote.example.com/remote-pair#code=abc123"),
        Some(CodeNomadLink::Pairing {
            base_url: "https://remote.example.com".into(),
            entry_url: "https://remote.example.com/remote-pair#abc123".into(),
            tls_pin: None,
        })
    );
    assert_eq!(
        classify_link("https://remote.example.com/remote-pair?code=xyz789"),
        Some(CodeNomadLink::Pairing {
            base_url: "https://remote.example.com".into(),
            entry_url: "https://remote.example.com/remote-pair#xyz789".into(),
            tls_pin: None,
        })
    );
    assert_eq!(
        classify_link("https://remote.example.com/remote-pair"),
        None
    );
    assert_eq!(classify_link("https://remote.example.com/#frag"), None);
    assert_eq!(classify_link("https://user@remote.example.com"), None);
    assert_eq!(classify_link("ftp://remote.example.com"), None);
    assert!(id_ok("srv-abc_123"));
    assert!(!id_ok("../evil"));
    assert!(!id_ok("a?b=c"));
}

#[test]
fn ssh_host_validation_and_display_name_disambiguation() {
    assert!(valid_ssh_host("dev.example.com"));
    assert!(valid_ssh_host("user@10.0.0.1"));
    assert!(!valid_ssh_host(""));
    assert!(!valid_ssh_host("-bad-flag"));
    assert!(!valid_ssh_host("host with spaces"));

    let a = RemoteServerProfile {
        id: "a".into(),
        name: "mybox.local:9899".into(),
        base_url: "https://mybox.local:9899".into(),
        skip_tls_verify: false,
        tls_pin: None,
        ssh: None,
        extra: Default::default(),
    };
    let b = RemoteServerProfile {
        id: "b".into(),
        name: "".into(),
        base_url: "https://mybox.local:9900".into(),
        skip_tls_verify: false,
        tls_pin: None,
        ssh: None,
        extra: Default::default(),
    };
    assert_eq!(display_name(&a, std::slice::from_ref(&a)), "mybox.local");
    assert_eq!(display_name(&a, &[a.clone(), b]), "mybox.local:9899");
}

#[test]
fn parse_profiles_filters_malformed_entries_and_preserves_timestamps() {
    let state = json!({
        "remoteServers": [
            {
                "id": "srv-1",
                "name": "Studio",
                "baseUrl": "https://studio.local:9899",
                "skipTlsVerify": true,
                "createdAt": "2026-11-29T01:00:00.000Z",
                "updatedAt": "2026-11-29T02:00:00.000Z",
                "lastConnectedAt": "2026-11-29T03:00:00.000Z"
            },
            { "id": "", "name": "Bad", "baseUrl": "https://bad.local" },
            { "id": "srv-2", "name": "SSH", "baseUrl": "http://127.0.0.1:9899", "ssh": { "host": "studio" } }
        ]
    });
    let profiles = parse_profiles(&state);
    assert_eq!(profiles.len(), 2);
    assert_eq!(profiles[0].id, "srv-1");
    assert!(profiles[0].skip_tls_verify);
    assert_eq!(
        profiles[0].extra.get("createdAt"),
        Some(&json!("2026-11-29T01:00:00.000Z"))
    );
    assert_eq!(
        profiles[0].extra.get("lastConnectedAt"),
        Some(&json!("2026-11-29T03:00:00.000Z"))
    );
    assert_eq!(profiles[1].ssh.as_ref().unwrap().host, "studio");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn admit_profile_validates_contract_proof_and_attaches_relay_headers() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let proof = "a".repeat(43);
        let proof_srv = proof.clone();
        let expected_origin = format!("http://{addr}");
        let expected_origin_srv = expected_origin.clone();

        let server = tokio::spawn(async move {
            let mut seen_headers = Vec::new();
            let cases: Vec<(&str, Option<String>, &str)> = vec![
                (
                    "200 OK",
                    Some(proof_srv.clone()),
                    r#"{"serverId":"server-a","apiContract":1,"capabilities":["opencode-admin"]}"#,
                ),
                // Follow-up relayed GET to verify pinned proof + loopback Origin
                (
                    "200 OK",
                    None,
                    r#"{"state":"ready","serviceState":"ready","currentVersion":"2.4.2"}"#,
                ),
                ("401 Unauthorized", None, r#"{"error":"auth"}"#),
                ("404 Not Found", None, r#"{"error":"unknown_server"}"#),
                ("426 Upgrade Required", None, r#"{"error":"refused"}"#),
                (
                    "200 OK",
                    None,
                    r#"{"serverId":"server-a","apiContract":1}"#,
                ),
                (
                    "200 OK",
                    Some(proof_srv),
                    r#"{"serverId":"server-a","apiContract":2}"#,
                ),
                ("503 Service Unavailable", None, r#"{"error":"unreachable"}"#),
            ];
            for (status, reply_proof, body) in cases {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).await.unwrap();
                seen_headers.push(String::from_utf8_lossy(&buf[..n]).into_owned());
                let extra = reply_proof.map_or_else(String::new, |p| {
                    format!("X-CodeNomad-Backend-Authority: {p}\r\n")
                });
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(reply.as_bytes()).await.unwrap();
            }
            assert!(
                seen_headers[0].starts_with("GET /api/backends/a/api/meta HTTP/1.1")
                    && seen_headers[0]
                        .to_ascii_lowercase()
                        .contains("x-codenomad-backend-authority: bootstrap")
                    && seen_headers[0]
                        .to_ascii_lowercase()
                        .contains(&format!("origin: {}", expected_origin_srv.to_ascii_lowercase())),
                "bootstrap admission request must carry bootstrap proof and loopback Origin: {}",
                seen_headers[0]
            );
            assert!(
                seen_headers[1].starts_with("GET /api/backends/a/api/opencode/update HTTP/1.1")
                    && seen_headers[1]
                        .to_ascii_lowercase()
                        .contains(&format!("x-codenomad-backend-authority: {}", "a".repeat(43)))
                    && seen_headers[1]
                        .to_ascii_lowercase()
                        .contains(&format!("origin: {}", expected_origin_srv.to_ascii_lowercase())),
                "relayed follow-up request must carry pinned proof and loopback Origin: {}",
                seen_headers[1]
            );
        });

        let host = Backend::connect(&format!("http://{addr}"), "").await.unwrap();
        let profile = RemoteServerProfile {
            id: "a".into(),
            name: "Buildbox".into(),
            base_url: "http://buildbox.test".into(),
            skip_tls_verify: false,
            tls_pin: None,
            ssh: None,
            extra: Default::default(),
        };

        let remote = admit_profile(&host, &profile).await.unwrap();
        assert!(remote.client.relayed());
        assert_eq!(remote.client.server_identity(), Some("server-a"));
        assert!(remote.client.supports("opencode-admin"));
        let status = crate::settings::opencode_status(&remote, false).await.unwrap();
        assert_eq!(status.current.as_deref(), Some("2.4.2"));

        assert_eq!(
            admit_profile(&host, &profile).await.unwrap_err(),
            RemoteAdmissionError::Unauthorized
        );
        assert_eq!(
            admit_profile(&host, &profile).await.unwrap_err(),
            RemoteAdmissionError::Refused
        );
        assert_eq!(
            admit_profile(&host, &profile).await.unwrap_err(),
            RemoteAdmissionError::Refused
        );
        assert_eq!(
            admit_profile(&host, &profile).await.unwrap_err(),
            RemoteAdmissionError::Refused
        );
        assert_eq!(
            admit_profile(&host, &profile).await.unwrap_err(),
            RemoteAdmissionError::Refused
        );
        assert_eq!(
            admit_profile(&host, &profile).await.unwrap_err(),
            RemoteAdmissionError::Unreachable
        );

        server.await.unwrap();
    });
}

#[test]
fn relay_status_failure_and_strict_loopback_origin_classify_accurately() {
    assert_eq!(
        relay_status_failure(reqwest::StatusCode::UNAUTHORIZED),
        Some(RemoteAdmissionError::Unauthorized)
    );
    assert_eq!(
        relay_status_failure(reqwest::StatusCode::NOT_FOUND),
        Some(RemoteAdmissionError::Refused)
    );
    assert_eq!(
        relay_status_failure(reqwest::StatusCode::UPGRADE_REQUIRED),
        Some(RemoteAdmissionError::Refused)
    );
    assert_eq!(
        relay_status_failure(reqwest::StatusCode::FORBIDDEN),
        Some(RemoteAdmissionError::Unreachable)
    );
    assert_eq!(
        relay_status_failure(reqwest::StatusCode::INTERNAL_SERVER_ERROR),
        None
    );
    assert_eq!(
        relay_status_failure(reqwest::StatusCode::SERVICE_UNAVAILABLE),
        None
    );
    for code in [
        "unreachable",
        "tls_error",
        "ssh_unavailable",
        "ssh_host_key",
        "ssh_auth",
    ] {
        assert_eq!(
            relay_response_failure(
                reqwest::StatusCode::BAD_GATEWAY,
                Some(&json!({"error": code})),
                false,
            ),
            Some(RemoteAdmissionError::Unreachable),
            "502 {code} must map to Unreachable"
        );
    }
    assert_eq!(
        relay_response_failure(
            reqwest::StatusCode::BAD_GATEWAY,
            Some(&json!({"error": "service_activation_failed"})),
            false,
        ),
        None
    );
    assert_eq!(
        relay_response_failure(
            reqwest::StatusCode::BAD_GATEWAY,
            Some(&json!({"success": false, "error": "upgrade_failed"})),
            false,
        ),
        None
    );
    assert_eq!(
        relay_response_failure(reqwest::StatusCode::BAD_GATEWAY, None, true),
        Some(RemoteAdmissionError::Unreachable)
    );
    #[cfg(not(target_arch = "wasm32"))]
    {
        assert_eq!(
            crate::http::strict_loopback_origin("http://127.0.0.1:9899/api/backends/a/"),
            Some("http://127.0.0.1:9899".into())
        );
        assert_eq!(
            crate::http::strict_loopback_origin("http://localhost:9899/"),
            Some("http://localhost:9899".into())
        );
        assert_eq!(
            crate::http::strict_loopback_origin("http://[::1]:9899/"),
            Some("http://[::1]:9899".into())
        );
        assert_eq!(
            crate::http::strict_loopback_origin("http://0.0.0.0:9899/"),
            None
        );
        assert_eq!(
            crate::http::strict_loopback_origin("https://remote.example.com:9899/"),
            None
        );
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn with_admitted_profile(
    recheck: Option<&'static str>,
    check: impl AsyncFnOnce(Backend),
) {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let proof = "a".repeat(43);

        let server = tokio::spawn(async move {
            let meta = r#"{"serverId":"server-a","apiContract":1,"system":{"platform":"macos"}}"#;
            let first = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-CodeNomad-Backend-Authority: {proof}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{meta}",
                meta.len()
            );
            let next = recheck.map(|status| {
                format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            });
            for reply in std::iter::once(first).chain(next) {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = BufReader::new(stream);
                let mut line = String::new();
                stream.read_line(&mut line).await.unwrap();
                assert_eq!(line, "GET /api/backends/a/api/meta HTTP/1.1\r\n");
                while line != "\r\n" {
                    line.clear();
                    assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
                }
                stream.get_mut().write_all(reply.as_bytes()).await.unwrap();
            }
        });

        let host = Backend::connect(&format!("http://{addr}"), "")
            .await
            .unwrap();
        let profile = RemoteServerProfile {
            id: "a".into(),
            name: "Buildbox".into(),
            base_url: "http://buildbox.test".into(),
            skip_tls_verify: false,
            tls_pin: None,
            ssh: None,
            extra: Default::default(),
        };
        let remote = admit_profile(&host, &profile).await.unwrap();
        assert!(remote.client.relayed());
        assert_eq!(remote.client.server_identity(), Some("server-a"));
        check(remote).await;
        tokio::time::timeout(std::time::Duration::from_secs(5), server)
            .await
            .unwrap()
            .unwrap();
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn relayed_attest_server_handles_302_redirect_without_panicking() {
    with_admitted_profile(Some("302 Found\r\nLocation: /login"), async |remote| {
        let err = remote
            .attest_server()
            .await
            .expect_err("302 redirect on /api/meta must return Err without panicking");
        assert_eq!(relay_error(&err), None);
    });
}
