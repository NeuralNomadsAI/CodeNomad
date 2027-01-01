//! Requests of a window that holds browsers to its server, over its authenticated connection.
use std::time::Duration;

use serde_json::json;

use crate::{backend::Backend, history::Result};

const TIMEOUT: Duration = Duration::from_secs(5);

/// A paired connection can reach another computer through a loopback port forward.
pub fn remote(backend: &Backend) -> bool {
    backend.client.relayed()
        || backend.client.is_paired_device()
        || !crate::http::is_loopback_http_url(&backend.base)
}

/// The hold's address on the local server, behind its relay for a saved server, or on the server
/// a phone reaches directly over HTTPS.
fn endpoint(backend: &Backend, hold_id: &str) -> Result<String> {
    let url = reqwest::Url::parse(&backend.base)?;
    let loopback = matches!(url.host_str(), Some("127.0.0.1" | "localhost"));
    let supported = match url.scheme() {
        "http" => loopback,
        "https" => !loopback || remote(backend),
        _ => false,
    };
    if !supported
        || !(url.path() == "/" || backend.client.relayed() && url.path().ends_with('/'))
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("A local desktop browser connection is required".into());
    }
    if hold_id.len() != 36
        || !hold_id.bytes().enumerate().all(|(index, ch)| match index {
            8 | 13 | 18 | 23 => ch == b'-',
            _ => ch.is_ascii_hexdigit(),
        })
    {
        return Err("Invalid browser hold ID".into());
    }
    Ok(url
        .join(&format!("api/native-browser/holds/{hold_id}"))?
        .into())
}

async fn no_content(request: crate::http::RequestBuilder) -> Result<()> {
    let response = request.timeout(TIMEOUT).send().await?.error_for_status()?;
    if response.status() != reqwest::StatusCode::NO_CONTENT {
        return Err("The browser hold was not acknowledged".into());
    }
    Ok(())
}

/// `window_instance` and `computer` name the holding window, as `developer.targets` does, and `tab` its project tab.
pub async fn hold_native_browser(
    backend: &Backend,
    hold_id: &str,
    idle: bool,
    has_preview: bool,
    window_instance: Option<&str>,
    computer: Option<&str>,
    tab: Option<&str>,
) -> Result<()> {
    let mut body = json!({
        "workspaceId": backend.workspace,
        "sessionId": backend.session,
        "idle": idle,
        "hasPreview": has_preview,
    });
    let named = [
        ("windowInstance", window_instance),
        ("computer", computer),
        ("tab", tab),
    ];
    for (key, value) in named {
        if let Some(value) = value {
            body[key] = value.into();
        }
    }
    no_content(
        backend
            .client
            .put(endpoint(backend, hold_id)?)
            .header("x-codenomad-preview-channel", "1")
            .json(&body),
    )
    .await
}

pub async fn release_native_browser(backend: &Backend, hold_id: &str) -> Result<()> {
    no_content(backend.client.delete(endpoint(backend, hold_id)?)).await
}

pub async fn next_native_browser_request(
    backend: &Backend,
    hold_id: &str,
) -> Result<Option<serde_json::Value>> {
    let response = backend
        .client
        .get(format!("{}/channel", endpoint(backend, hold_id)?))
        .timeout(Duration::from_secs(12))
        .send()
        .await?
        .error_for_status()?;
    if response.status() == reqwest::StatusCode::NO_CONTENT {
        return Ok(None);
    }
    Ok(Some(
        // Uploads carry up to 5 MiB of file bytes as base64 through the owned hold channel.
        crate::backend::read_json_limited(response, 8 * 1024 * 1024).await?,
    ))
}

pub async fn answer_native_browser_request(
    backend: &Backend,
    hold_id: &str,
    request_id: &str,
    result: std::result::Result<serde_json::Value, String>,
) -> Result<()> {
    let reply = match result {
        Ok(value) => json!({"type":"ok", "value":value}),
        Err(message) => json!({"type":"error", "message":message}),
    };
    no_content(
        backend
            .client
            .post(format!("{}/channel", endpoint(backend, hold_id)?))
            .json(&json!({"id":request_id, "reply":reply})),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};

    #[test]
    fn authenticated_hold_renewal_and_release_use_the_exact_local_endpoint() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/", listener.local_addr().unwrap());
        let id = crate::http::random_uuid_v4().unwrap();
        let expected = format!("/api/native-browser/holds/{id}");
        let cookie = "A".repeat(43);
        let mut backend = Backend::connect_with_session_cookie(&address, "cn", &cookie).unwrap();
        backend.workspace = "workspace".into();
        backend.session = "ses_test".into();
        let server = std::thread::spawn(move || {
            for method in ["PUT", "PUT", "DELETE"] {
                let (stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(TIMEOUT)).unwrap();
                let mut stream = BufReader::new(stream);
                let mut head = String::new();
                stream.read_line(&mut head).unwrap();
                assert_eq!(head.trim(), format!("{method} {expected} HTTP/1.1"));
                let mut length = 0;
                let mut authorized = false;
                loop {
                    let mut line = String::new();
                    assert_ne!(stream.read_line(&mut line).unwrap(), 0);
                    if line == "\r\n" {
                        break;
                    }
                    if let Some((name, value)) = line.trim().split_once(':') {
                        if name.eq_ignore_ascii_case("content-length") {
                            length = value.trim().parse().unwrap();
                        }
                        if name.eq_ignore_ascii_case("cookie") {
                            authorized = value.trim() == format!("cn={cookie}");
                        }
                    }
                }
                assert!(authorized);
                let mut bytes = vec![0; length];
                stream.read_exact(&mut bytes).unwrap();
                if method == "PUT" {
                    assert_eq!(
                        serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
                        json!({"workspaceId":"workspace","sessionId":"ses_test","idle":false,"hasPreview":true,"windowInstance":"win-1","tab":"tab-0"})
                    );
                } else {
                    assert!(bytes.is_empty());
                }
                stream
                    .get_mut()
                    .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                    .unwrap();
            }
        });
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                hold_native_browser(
                    &backend,
                    &id,
                    false,
                    true,
                    Some("win-1"),
                    None,
                    Some("tab-0"),
                )
                .await
                .unwrap();
                hold_native_browser(
                    &backend,
                    &id,
                    false,
                    true,
                    Some("win-1"),
                    None,
                    Some("tab-0"),
                )
                .await
                .unwrap();
                release_native_browser(&backend, &id).await.unwrap();
                backend.base = "https://127.0.0.1:9/".into();
                assert!(
                    hold_native_browser(
                        &backend,
                        &id,
                        false,
                        true,
                        Some("win-1"),
                        None,
                        Some("tab-0")
                    )
                    .await
                    .unwrap_err()
                    .to_string()
                    .contains("local desktop")
                );
                backend.base = "http://127.0.0.1:9/proxy/".into();
                assert!(
                    release_native_browser(&backend, &id)
                        .await
                        .unwrap_err()
                        .to_string()
                        .contains("local desktop")
                );
            });
        server.join().unwrap();
    }

    #[test]
    fn a_paired_server_keeps_https_through_a_loopback_forward() {
        let id = crate::http::random_uuid_v4().unwrap();
        for base in [
            "https://127.0.0.1:9898/",
            "https://localhost:9898/",
            "https://[::1]:9898/",
        ] {
            let paired = Backend::connect_with_device_cookie(base, "paired-device").unwrap();
            assert!(remote(&paired));
            assert_eq!(
                endpoint(&paired, &id).unwrap(),
                format!("{base}api/native-browser/holds/{id}")
            );
        }
        let local = Backend::unauthenticated("http://127.0.0.1:9898/").unwrap();
        assert!(!remote(&local));
    }

    #[test]
    fn a_direct_https_server_is_held_and_plain_http_elsewhere_is_not() {
        let mut backend = Backend::unauthenticated("https://desk.example:9898/").unwrap();
        let id = crate::http::random_uuid_v4().unwrap();
        assert_eq!(
            endpoint(&backend, &id).unwrap(),
            format!("https://desk.example:9898/api/native-browser/holds/{id}")
        );
        backend.base = "http://desk.example:9898/".into();
        assert!(endpoint(&backend, &id).is_err());
    }

    #[test]
    fn a_saved_server_is_held_behind_the_local_relay() {
        let host = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        let base = format!("{}api/backends/a/", host.base);
        let proof = reqwest::header::HeaderValue::from_str(&"a".repeat(43)).unwrap();
        let relayed = Backend {
            client: host.client.for_relay(base.clone(), proof, None),
            base: base.clone(),
            ..host
        };
        let id = crate::http::random_uuid_v4().unwrap();
        assert!(remote(&relayed));
        assert_eq!(
            endpoint(&relayed, &id).unwrap(),
            format!("{base}api/native-browser/holds/{id}")
        );
    }
}
