//! SideCars REST client (`/api/sidecars`) and live SSE event parsing (`sidecar.updated`, `sidecar.removed`).
use crate::{
    backend::{Backend, read_json},
    history::Result,
};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PrefixMode {
    #[default]
    Strip,
    Preserve,
}

impl PrefixMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Strip => "strip",
            Self::Preserve => "preserve",
        }
    }

    pub fn parse(raw: &str) -> Self {
        if raw == "preserve" {
            Self::Preserve
        } else {
            Self::Strip
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SideCarStatus {
    Running,
    #[default]
    Stopped,
}

impl SideCarStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Stopped => "stopped",
        }
    }

    pub fn is_running(self) -> bool {
        self == Self::Running
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SideCar {
    pub id: String,
    pub name: String,
    pub port: u16,
    pub insecure: bool,
    pub prefix_mode: PrefixMode,
    pub status: SideCarStatus,
    pub created_at: String,
    pub updated_at: String,
}

impl SideCar {
    pub fn proxy_base_path(&self) -> String {
        proxy_base_path(&self.id)
    }

    pub fn shell_url(&self, backend_base: &str) -> String {
        shell_url(backend_base, &self.id)
    }

    pub fn direct_url(&self) -> String {
        let scheme = if self.insecure { "http" } else { "https" };
        format!("{scheme}://127.0.0.1:{}/", self.port)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SideCarInput {
    pub name: String,
    pub port: u16,
    pub insecure: bool,
    pub prefix_mode: PrefixMode,
}

/// Match `buildSideCarId` on the server and `deriveSidecarId` in Solid UI.
pub fn derive_id(name: &str) -> Option<String> {
    let mut id = String::new();
    for ch in name.trim().to_lowercase().chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            id.push(ch);
        } else if !id.ends_with('-') {
            id.push('-');
        }
    }
    let trimmed = id.trim_matches('-');
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// JS `encodeURIComponent`-compatible encoding for SideCar path segments.
pub fn encode_component(value: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
            )
        {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0f) as usize] as char);
        }
    }
    out
}

pub fn proxy_base_path(id: &str) -> String {
    format!("/sidecars/{}", encode_component(id))
}

pub fn shell_url(backend_base: &str, id: &str) -> String {
    let base = backend_base.trim_end_matches('/');
    format!("{base}{}/", proxy_base_path(id))
}

pub fn parse_sidecar(value: &Value) -> Option<SideCar> {
    let id = value["id"].as_str()?.trim();
    let name = value["name"].as_str()?.trim();
    if id.is_empty() || name.is_empty() {
        return None;
    }
    let port_raw = value["port"].as_u64()?;
    let port = u16::try_from(port_raw).ok().filter(|p| *p > 0)?;
    let insecure = value["insecure"].as_bool()?;
    let prefix_mode = match value["prefixMode"].as_str()? {
        "strip" => PrefixMode::Strip,
        "preserve" => PrefixMode::Preserve,
        _ => return None,
    };
    let status = match value["status"].as_str() {
        Some("running") => SideCarStatus::Running,
        _ => SideCarStatus::Stopped,
    };
    Some(SideCar {
        id: id.to_owned(),
        name: name.to_owned(),
        port,
        insecure,
        prefix_mode,
        status,
        created_at: value["createdAt"].as_str().unwrap_or_default().to_owned(),
        updated_at: value["updatedAt"].as_str().unwrap_or_default().to_owned(),
    })
}

fn extract_error(status: reqwest::StatusCode, body: &[u8]) -> String {
    if let Ok(value) = serde_json::from_slice::<Value>(body)
        && let Some(msg) = value["error"]
            .as_str()
            .or_else(|| value["message"].as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        return msg.to_owned();
    }
    let text = String::from_utf8_lossy(body);
    let trimmed = text.trim();
    if !trimmed.is_empty() && trimmed.len() <= 256 {
        trimmed.to_owned()
    } else {
        format!("Request failed ({})", status.as_u16())
    }
}

async fn read_checked_json(response: reqwest::Response) -> Result<Value> {
    let status = response.status();
    if !status.is_success() {
        let bytes = response.bytes().await.unwrap_or_default();
        return Err(extract_error(status, &bytes).into());
    }
    read_json(response).await
}

pub async fn list(backend: &Backend) -> Result<Vec<SideCar>> {
    let request = backend
        .client
        .get(format!("{}api/sidecars", backend.base))
        .header(reqwest::header::CACHE_CONTROL, "no-store");
    #[cfg(target_arch = "wasm32")]
    let request = request.fetch_cache_no_store();
    let value = read_checked_json(request.send().await?).await?;
    let items = value["sidecars"]
        .as_array()
        .ok_or("Invalid SideCars response")?;
    let mut out: Vec<SideCar> = items
        .iter()
        .map(|item| parse_sidecar(item).ok_or("Invalid SideCars response"))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(out)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MutationError {
    /// Server returned a definitive 4xx refusal (other than 408 Request Timeout); the write did not commit.
    Refused { status: u16, message: String },
    /// Transport dropped, timed out, returned 5xx/408, or returned an unreadable response; commit state is unknown.
    Uncertain(String),
}

impl MutationError {
    pub fn is_definitive_refusal(&self) -> bool {
        matches!(self, Self::Refused { .. })
    }
}

impl std::fmt::Display for MutationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused { message, .. } | Self::Uncertain(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for MutationError {}

async fn read_mutation_json(
    response: reqwest::Response,
) -> std::result::Result<Value, MutationError> {
    let status = response.status();
    if !status.is_success() {
        let bytes = response.bytes().await.unwrap_or_default();
        let message = extract_error(status, &bytes);
        return if status.is_client_error() && status != reqwest::StatusCode::REQUEST_TIMEOUT {
            Err(MutationError::Refused {
                status: status.as_u16(),
                message,
            })
        } else {
            Err(MutationError::Uncertain(message))
        };
    }
    read_json(response)
        .await
        .map_err(|err| MutationError::Uncertain(err.to_string()))
}

pub async fn create(
    backend: &Backend,
    input: &SideCarInput,
) -> std::result::Result<SideCar, MutationError> {
    let payload = json!({
        "kind": "port",
        "name": input.name.trim(),
        "port": input.port,
        "insecure": input.insecure,
        "prefixMode": input.prefix_mode.as_str(),
    });
    let response = backend
        .client
        .post(format!("{}api/sidecars", backend.base))
        .json(&payload)
        .send()
        .await
        .map_err(|err| MutationError::Uncertain(err.to_string()))?;
    let value = read_mutation_json(response).await?;
    parse_sidecar(&value).ok_or_else(|| MutationError::Uncertain("Invalid SideCar response".into()))
}

pub async fn update(
    backend: &Backend,
    id: &str,
    input: &SideCarInput,
) -> std::result::Result<SideCar, MutationError> {
    let payload = json!({
        "name": input.name.trim(),
        "port": input.port,
        "insecure": input.insecure,
        "prefixMode": input.prefix_mode.as_str(),
    });
    let response = backend
        .client
        .put(format!(
            "{}api/sidecars/{}",
            backend.base,
            encode_component(id)
        ))
        .json(&payload)
        .send()
        .await
        .map_err(|err| MutationError::Uncertain(err.to_string()))?;
    let value = read_mutation_json(response).await?;
    parse_sidecar(&value).ok_or_else(|| MutationError::Uncertain("Invalid SideCar response".into()))
}

pub async fn delete(backend: &Backend, id: &str) -> std::result::Result<(), MutationError> {
    let response = backend
        .client
        .delete(format!(
            "{}api/sidecars/{}",
            backend.base,
            encode_component(id)
        ))
        .send()
        .await
        .map_err(|err| MutationError::Uncertain(err.to_string()))?;
    let status = response.status();
    if !status.is_success() {
        let bytes = response.bytes().await.unwrap_or_default();
        let message = extract_error(status, &bytes);
        return if status.is_client_error() && status != reqwest::StatusCode::REQUEST_TIMEOUT {
            Err(MutationError::Refused {
                status: status.as_u16(),
                message,
            })
        } else {
            Err(MutationError::Uncertain(message))
        };
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slug_paths_and_parsing_match_server_contract() {
        assert_eq!(
            derive_id("  My Docs -- Server! ").as_deref(),
            Some("my-docs-server")
        );
        assert_eq!(derive_id("Été 2").as_deref(), Some("t-2"));
        assert_eq!(derive_id(" !! "), None);
        assert_eq!(proxy_base_path("my app"), "/sidecars/my%20app");
        assert_eq!(
            shell_url("http://127.0.0.1:9898/", "docs"),
            "http://127.0.0.1:9898/sidecars/docs/"
        );

        let parsed = parse_sidecar(&json!({
            "id": "docs",
            "kind": "port",
            "name": "Docs",
            "port": 4000,
            "insecure": true,
            "prefixMode": "preserve",
            "status": "running",
            "createdAt": "2026-01-01T00:00:00Z",
            "updatedAt": "2026-01-01T00:00:00Z"
        }))
        .expect("valid sidecar");
        assert_eq!(parsed.id, "docs");
        assert_eq!(parsed.port, 4000);
        assert!(parsed.insecure);
        assert_eq!(parsed.prefix_mode, PrefixMode::Preserve);
        assert_eq!(parsed.status, SideCarStatus::Running);
        assert_eq!(parsed.direct_url(), "http://127.0.0.1:4000/");
        assert!(parse_sidecar(&json!({"id": "bad", "name": "Bad", "port": 0})).is_none());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn rest_endpoints_round_trip_list_create_update_and_delete() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
            let addr = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                let responses = [
                    (
                        "GET /api/sidecars ",
                        "200 OK",
                        r#"{"sidecars":[{"id":"docs","kind":"port","name":"Docs","port":3000,"insecure":true,"prefixMode":"strip","status":"running","createdAt":"t","updatedAt":"t"}]}"#,
                    ),
                    (
                        "POST /api/sidecars ",
                        "201 Created",
                        r#"{"id":"api","kind":"port","name":"API","port":8080,"insecure":false,"prefixMode":"preserve","status":"stopped","createdAt":"t","updatedAt":"t"}"#,
                    ),
                    (
                        "PUT /api/sidecars/api ",
                        "200 OK",
                        r#"{"id":"api","kind":"port","name":"API v2","port":8081,"insecure":true,"prefixMode":"strip","status":"running","createdAt":"t","updatedAt":"t2"}"#,
                    ),
                    ("DELETE /api/sidecars/api ", "204 No Content", ""),
                ];
                for (expected_prefix, status, body) in responses {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let mut buf = vec![0u8; 4096];
                    let n = socket.read(&mut buf).await.unwrap();
                    let req = String::from_utf8_lossy(&buf[..n]);
                    assert!(
                        req.starts_with(expected_prefix),
                        "expected {expected_prefix}, got {req}"
                    );
                    let reply = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    socket.write_all(reply.as_bytes()).await.unwrap();
                }
            });

            let backend =
                Backend::unauthenticated(&format!("http://127.0.0.1:{}/", addr.port())).unwrap();
            let items = list(&backend).await.unwrap();
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].id, "docs");
            assert!(items[0].status.is_running());

            let created = create(
                &backend,
                &SideCarInput {
                    name: "API".into(),
                    port: 8080,
                    insecure: false,
                    prefix_mode: PrefixMode::Preserve,
                },
            )
            .await
            .unwrap();
            assert_eq!(created.id, "api");
            assert_eq!(created.prefix_mode, PrefixMode::Preserve);

            let updated = update(
                &backend,
                "api",
                &SideCarInput {
                    name: "API v2".into(),
                    port: 8081,
                    insecure: true,
                    prefix_mode: PrefixMode::Strip,
                },
            )
            .await
            .unwrap();
            assert_eq!(updated.name, "API v2");
            assert_eq!(updated.port, 8081);

            delete(&backend, "api").await.unwrap();
            server.await.unwrap();
        });
    }
}
