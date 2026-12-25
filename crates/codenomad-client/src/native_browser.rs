//! Native desktop requests to the managed local server, using its authenticated connection.
use std::{
    sync::OnceLock,
    time::{Duration, Instant, SystemTime},
};

use serde::Deserialize;
use serde_json::json;

use crate::{backend::Backend, history::Result};

const TIMEOUT: Duration = Duration::from_secs(5);

/// The hold's address on the local server, or behind its relay for a saved server.
fn endpoint(backend: &Backend, hold_id: &str) -> Result<String> {
    let url = reqwest::Url::parse(&backend.base)?;
    if url.scheme() != "http"
        || !matches!(url.host_str(), Some("127.0.0.1" | "localhost"))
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

/// What a window tells the server of the conversation it holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HoldState {
    pub idle: bool,
    pub has_preview: bool,
    /// When the user last acted here while the conversation was shown.
    pub watched: Option<Instant>,
    pub page: Option<Page>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    pub url: String,
    pub title: String,
    /// By the clock: a computer that wakes up counts the time it slept.
    pub opened: SystemTime,
}

/// The conversation's preview, open in the application of another computer.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Elsewhere {
    pub computer: String,
    pub url: String,
    pub title: String,
}

/// Names this application among those that hold the same conversation.
fn client_id() -> Option<&'static str> {
    static ID: OnceLock<Option<String>> = OnceLock::new();
    ID.get_or_init(|| crate::http::random_uuid_v4().ok())
        .as_deref()
}

fn computer() -> &'static str {
    static NAME: OnceLock<String> = OnceLock::new();
    NAME.get_or_init(|| crate::pairing::computer_name().unwrap_or_default())
}

pub async fn hold_native_browser(
    backend: &Backend,
    hold_id: &str,
    state: &HoldState,
) -> Result<Option<Elsewhere>> {
    // Times travel as ages: two computers' clocks disagree.
    let watched = state.watched.map(|at| at.elapsed().as_millis() as u64);
    let page = state.page.as_ref().map(|page| {
        let opened = page.opened.elapsed().unwrap_or_default();
        json!({
            "url": page.url,
            "title": page.title,
            "openedAgo": opened.as_millis() as u64,
        })
    });
    let response = backend
        .client
        .put(endpoint(backend, hold_id)?)
        .header("x-codenomad-preview-channel", "1")
        .json(&json!({
            "workspaceId": backend.workspace,
            "sessionId": backend.session,
            "idle": state.idle,
            "hasPreview": state.has_preview,
            "report": client_id().map(|client| json!({
                "client": client,
                "computer": computer(),
                "watchedAgo": watched,
                "page": page,
            })),
        }))
        .timeout(TIMEOUT)
        .send()
        .await?
        .error_for_status()?;
    // A server that does not relate computers acknowledges without a body.
    if response.status() == reqwest::StatusCode::NO_CONTENT {
        return Ok(None);
    }
    let mut answer = crate::backend::read_json(response).await?;
    Ok(serde_json::from_value(answer["elsewhere"].take())?)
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
                    let mut body = serde_json::from_slice::<serde_json::Value>(&bytes).unwrap();
                    let page = body["report"].take()["page"].take();
                    assert_eq!(
                        body,
                        json!({"workspaceId":"workspace","sessionId":"ses_test","idle":false,"hasPreview":true,"report":null})
                    );
                    assert_eq!(page["url"], "http://localhost:3000/");
                    assert!(page["openedAgo"].as_u64().is_some());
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
                let state = HoldState {
                    has_preview: true,
                    page: Some(Page {
                        url: "http://localhost:3000/".into(),
                        title: "Shop".into(),
                        opened: SystemTime::now(),
                    }),
                    ..Default::default()
                };
                for _ in 0..2 {
                    let elsewhere = hold_native_browser(&backend, &id, &state).await.unwrap();
                    assert_eq!(elsewhere, None);
                }
                release_native_browser(&backend, &id).await.unwrap();
                backend.base = "https://127.0.0.1:9/".into();
                assert!(
                    hold_native_browser(&backend, &id, &state)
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
        assert_eq!(
            endpoint(&relayed, &id).unwrap(),
            format!("{base}api/native-browser/holds/{id}")
        );
    }
}
